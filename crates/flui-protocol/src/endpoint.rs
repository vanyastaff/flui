//! A stream of an agent endpoint on this host, polled: the Windows named pipe or Unix domain
//! socket that the app's agent, the driver and the CLI's own endpoints read and write without
//! blocking (ADR-0238). [`PolledStream`] reads and writes it alike on every host: a read is
//! `Ok(0)` only once the peer has gone and `WouldBlock` while nothing has come, and a write that
//! finds no room is `WouldBlock`.
//!
//! A Unix domain socket behaves so already. A non-blocking Windows named pipe does not, in three
//! ways, and each has its rule here:
//!
//! - It answers a read with nothing to read the way it answers a closed pipe (`ERROR_NO_DATA`,
//!   which reads as the end of the stream). An empty write tells them apart: it fails only on a
//!   closed pipe. A pipe found closed is read once more, so what the peer wrote just before it
//!   closed is read before the end.
//! - It takes a write only whole, into its free buffer or a read the peer has pending, so a write
//!   larger than [`PIPE_WRITE_CHUNK`] would never move while the peer polls instead of blocking
//!   in a read. A write offers at most that much at a time, and goes on while the peer takes it.
//! - A write it takes nothing of returns `Ok(0)`, which reads as `WouldBlock`.
//!
//! A side that polls also decides how soon it polls again. [`PollPace`] is that decision, one for
//! every loop over such a stream: at once while the stream moves, and otherwise after a wait.
//!
//! The stream is any whose shared reference reads and writes (`&S: Read + Write`), so this
//! crate names no OS type. It is for local endpoints only: a TCP stream (an `adb` forward) ends
//! with `Ok(0)` and is read directly.

use std::io::{self, Read, Write};

/// The most one write offers a Windows named pipe: the buffer the endpoints' listeners leave a
/// pipe at (`interprocess`'s default, 512 bytes, in each direction).
pub const PIPE_WRITE_CHUNK: usize = 512;

/// The most one write of a Windows named pipe carries, however fast its peer reads: a caller that
/// may have to stop looks between two writes.
#[cfg(any(windows, test))]
const PIPE_WRITE_MOST: usize = 128 * PIPE_WRITE_CHUNK;

/// How many polls in a row [`PollPace`] makes at once after the stream moved.
const POLLS_BEFORE_WAITING: usize = 64;

/// How soon a side that polls a stream polls it again.
///
/// While a frame crosses, the peer needs a few microseconds to take or bring the next part, and a
/// wait is a millisecond or more: a side that waited after each part would carry a pipe's 512 bytes
/// or a socket's buffer a wait. So for the first polls after the stream [moved](Self::moved) it
/// yields the processor and polls [again](Self::again), and after them its caller waits. A stream
/// that has not moved is waited for from the start: a peer that stopped costs no processor time.
#[derive(Debug, Clone, Copy, Default)]
pub struct PollPace {
    /// How many polls are left before the caller waits.
    left: usize,
}

impl PollPace {
    /// The stream moved, either way, or what the peer answers was just written.
    pub const fn moved(&mut self) {
        self.left = POLLS_BEFORE_WAITING;
    }

    /// After a poll that found the stream as it was: `true`, with the processor yielded, for the
    /// caller to poll again, and `false` for it to wait.
    pub fn again(&mut self) -> bool {
        if self.left == 0 {
            return false;
        }
        self.left -= 1;
        std::thread::yield_now();
        true
    }
}

/// A local endpoint's stream in non-blocking mode, read and written through
/// `&PolledStream`, as the [module](self) says.
#[derive(Debug)]
pub struct PolledStream<S> {
    stream: S,
}

impl<S> PolledStream<S> {
    /// `stream`, which the caller has put in non-blocking mode.
    #[must_use]
    pub const fn new(stream: S) -> Self {
        Self { stream }
    }
}

impl<S> Read for &PolledStream<S>
where
    for<'a> &'a S: Read + Write,
{
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut stream = &self.stream;
        #[cfg(windows)]
        {
            read_pipe(&mut stream, buf)
        }
        #[cfg(not(windows))]
        {
            stream.read(buf)
        }
    }
}

impl<S> Write for &PolledStream<S>
where
    for<'a> &'a S: Read + Write,
{
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut stream = &self.stream;
        #[cfg(windows)]
        {
            write_pipe(&mut stream, buf)
        }
        #[cfg(not(windows))]
        {
            stream.write(buf)
        }
    }

    /// Nothing is buffered here. A named pipe's flush waits until the peer has read everything,
    /// which a peer that stops reading never lets happen, so it is not asked for.
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// A non-blocking Windows named pipe's read, as the [module](self) says.
#[cfg(any(windows, test))]
fn read_pipe(pipe: &mut (impl Read + Write), buf: &mut [u8]) -> io::Result<usize> {
    match pipe.read(buf) {
        Ok(0) if !buf.is_empty() => match pipe.write(&[]) {
            Ok(_) => Err(io::Error::from(io::ErrorKind::WouldBlock)),
            // Closed between the read and the probe: what came before the end is read first.
            Err(_) => pipe.read(buf),
        },
        read => read,
    }
}

/// A non-blocking Windows named pipe's write, as the [module](self) says: what the peer takes of
/// `buf` without a pause, at most [`PIPE_WRITE_MOST`].
#[cfg(any(windows, test))]
fn write_pipe(pipe: &mut impl Write, buf: &[u8]) -> io::Result<usize> {
    if buf.is_empty() {
        return pipe.write(buf);
    }
    let buf = &buf[..buf.len().min(PIPE_WRITE_MOST)];
    let mut written = 0;
    while written < buf.len() {
        let rest = &buf[written..];
        match pipe.write(&rest[..rest.len().min(PIPE_WRITE_CHUNK)]) {
            Ok(0) if written == 0 => return Err(io::Error::from(io::ErrorKind::WouldBlock)),
            Err(error) if written == 0 => return Err(error),
            // What was taken is reported first; the next write meets the refusal or the failure.
            Ok(0) | Err(_) => break,
            Ok(taken) => written += taken,
        }
    }
    Ok(written)
}

/// The pipe rule's table, run on every host; `tests/endpoint.rs` drives [`PolledStream`] itself.
#[cfg(test)]
mod tests {
    use std::io;

    use super::{PIPE_WRITE_CHUNK, PIPE_WRITE_MOST, read_pipe, write_pipe};
    use crate::testing::{PipeAnswer, ScriptedPipe};

    /// What a read or a write came to: a count, or the kind of its error.
    type Outcome = Result<usize, io::ErrorKind>;

    /// A read case: the buffer's length, the pipe's answers to the reads and to the empty-write
    /// probes, and what the read comes to.
    struct ReadCase {
        case: &'static str,
        buf: usize,
        reads: &'static [PipeAnswer],
        probes: &'static [PipeAnswer],
        read: Outcome,
    }

    /// A read, from the pipe's answers to the read and to each probe after it: nothing has come
    /// while the pipe is open, the end once it is closed, and the bytes the peer wrote just
    /// before it closed; each probe is a write of nothing, and a read into no room probes not
    /// at all. Fails if an empty read is handed on as the end, a pipe found closed drops what
    /// it still holds, a probe writes bytes, or a read into no room probes.
    #[test]
    fn a_pipe_read_tells_nothing_yet_from_the_end() {
        use PipeAnswer::{Bytes, Closed};

        let cases = [
            ReadCase {
                case: "bytes",
                buf: 64,
                reads: &[Bytes(5)],
                probes: &[],
                read: Ok(5),
            },
            ReadCase {
                case: "nothing yet",
                buf: 64,
                reads: &[Bytes(0)],
                probes: &[Bytes(0)],
                read: Err(io::ErrorKind::WouldBlock),
            },
            ReadCase {
                case: "the end",
                buf: 64,
                reads: &[Bytes(0), Bytes(0)],
                probes: &[Closed],
                read: Ok(0),
            },
            ReadCase {
                case: "a line, then the end, between the read and the probe",
                buf: 64,
                reads: &[Bytes(0), Bytes(7)],
                probes: &[Closed],
                read: Ok(7),
            },
            ReadCase {
                case: "a failed read",
                buf: 64,
                reads: &[Closed],
                probes: &[],
                read: Err(io::ErrorKind::BrokenPipe),
            },
            ReadCase {
                case: "no room to read into",
                buf: 0,
                reads: &[Bytes(0)],
                probes: &[],
                read: Ok(0),
            },
        ];
        for ReadCase {
            case,
            buf,
            reads,
            probes,
            read,
        } in cases
        {
            let pipe = ScriptedPipe::new(reads.iter().copied(), probes.iter().copied());
            let outcome = read_pipe(&mut &pipe, &mut vec![0_u8; buf]).map_err(|error| error.kind());
            assert_eq!(outcome, read, "{case}");
            assert!(pipe.is_spent(), "{case}: every scripted call is made");
            assert_eq!(
                pipe.offered(),
                vec![0; probes.len()],
                "{case}: each probe writes nothing"
            );
        }
    }

    /// A write case: how much it offers the pipe, the pipe's answers, what the write comes to and
    /// how much each offer was.
    struct WriteCase {
        case: &'static str,
        len: usize,
        answers: Vec<PipeAnswer>,
        written: Outcome,
        offered: Vec<usize>,
    }

    /// A write offers the pipe at most its buffer at a time, goes on while the peer takes it, and
    /// comes back with what was taken once the pipe has no room or the write carried its most; one
    /// the pipe takes nothing of is `WouldBlock`. Fails if a write offers more than
    /// [`PIPE_WRITE_CHUNK`], hands on a write of nothing, returns to its caller after each chunk,
    /// or keeps its caller for as long as the peer reads.
    #[test]
    fn a_pipe_write_goes_on_while_its_peer_reads() {
        use PipeAnswer::{Bytes, Closed};
        const CHUNK: usize = PIPE_WRITE_CHUNK;

        let cases = [
            WriteCase {
                case: "small, taken",
                len: 100,
                answers: vec![Bytes(100)],
                written: Ok(100),
                offered: vec![100],
            },
            WriteCase {
                case: "large, taken",
                len: 2 * CHUNK + 100,
                answers: vec![Bytes(CHUNK), Bytes(CHUNK), Bytes(100)],
                written: Ok(2 * CHUNK + 100),
                offered: vec![CHUNK, CHUNK, 100],
            },
            WriteCase {
                case: "not taken",
                len: 4 * CHUNK,
                answers: vec![Bytes(0)],
                written: Err(io::ErrorKind::WouldBlock),
                offered: vec![CHUNK],
            },
            WriteCase {
                case: "taken in part",
                len: 4 * CHUNK,
                answers: vec![Bytes(CHUNK), Bytes(0)],
                written: Ok(CHUNK),
                offered: vec![CHUNK, CHUNK],
            },
            WriteCase {
                case: "more than a write carries",
                len: PIPE_WRITE_MOST + CHUNK,
                answers: vec![Bytes(CHUNK); PIPE_WRITE_MOST / CHUNK],
                written: Ok(PIPE_WRITE_MOST),
                offered: vec![CHUNK; PIPE_WRITE_MOST / CHUNK],
            },
            WriteCase {
                case: "empty",
                len: 0,
                answers: vec![Bytes(0)],
                written: Ok(0),
                offered: vec![0],
            },
            WriteCase {
                case: "closed",
                len: 100,
                answers: vec![Closed],
                written: Err(io::ErrorKind::BrokenPipe),
                offered: vec![100],
            },
            WriteCase {
                case: "closed after a chunk",
                len: 2 * CHUNK,
                answers: vec![Bytes(CHUNK), Closed],
                written: Ok(CHUNK),
                offered: vec![CHUNK, CHUNK],
            },
        ];
        for WriteCase {
            case,
            len,
            answers,
            written,
            offered,
        } in cases
        {
            let pipe = ScriptedPipe::new([], answers);
            let outcome = write_pipe(&mut &pipe, &vec![b'a'; len]).map_err(|error| error.kind());
            assert_eq!(outcome, written, "{case}");
            assert_eq!(pipe.offered(), offered, "{case}: what the write offered");
            assert!(pipe.is_spent(), "{case}: every scripted write is made");
        }
    }
}
