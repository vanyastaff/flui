//! The app's piped output streams, read while it runs.
//!
//! In `--json` mode each line goes out as `run.app.log {stream, line}`. A stream piped only so
//! that the run keeps its lines (standard error, for `app.process`) is written on to the run's
//! own standard error as it arrives: byte for byte on Unix, so a line still under way shows at
//! once, and line by line on Windows, whose console refuses bytes that are not UTF-8. Either way
//! each line of a watched stream goes to the process's [`ProcessRecord`] before it is written on,
//! with the time it was read, as does the start of a line still under way; the record learns
//! when the stream ends.
//!
//! A stream is read to its end whatever it holds: a line that is not UTF-8 is converted with
//! replacement characters, and one longer than [`MAX_PENDING`] is handed on in pieces, each cut
//! after a whole character, so the reader never stops early and leaves the app blocked on a full
//! pipe.

use std::borrow::Cow;
use std::cell::Cell;
use std::io::{self, Read, Write as _};
use std::thread::JoinHandle;
use std::time::Instant;

use crate::agent::app_process::ProcessRecord;
use crate::ui;

/// The most bytes of a line kept before it is handed on as a piece.
const MAX_PENDING: usize = 64 << 10;

/// The most bytes one read of a stream takes.
const READ_CHUNK: usize = 8 << 10;

/// Where a forwarded stream goes.
pub(super) struct Sinks {
    /// Emit each line as `run.app.log`; otherwise write the stream on to the run's standard
    /// error.
    pub(super) json: bool,
    /// The process whose lines this stream adds to, when the run keeps them.
    pub(super) record: Option<ProcessRecord>,
}

/// Forwards one of the app's output streams to `sinks`, on a thread that ends with the stream.
pub(super) fn forward<R: Read + Send + 'static>(
    stream: &'static str,
    mut reader: R,
    sinks: Sinks,
) -> Option<JoinHandle<()>> {
    std::thread::Builder::new()
        .name(format!("flui-app-{stream}"))
        .spawn(move || {
            let mut lines = Lines::default();
            // When the bytes under way were read: a line goes to the record before it is written
            // on, with the time it was read, so a stalled consumer of the run's output does not
            // push it past the exit's grace.
            let read_at = Cell::new(Instant::now());
            let mut each = |line: &str| {
                if let Some(record) = &sinks.record {
                    record.line(line, read_at.get());
                }
                if sinks.json {
                    ui::emit(
                        "run.app.log",
                        &serde_json::json!({ "stream": stream, "line": line }),
                    );
                } else if cfg!(windows) {
                    // A run whose own standard error is gone still reads the app's to its end.
                    let _ = writeln!(io::stderr().lock(), "{line}");
                }
            };
            let mut chunk = [0_u8; READ_CHUNK];
            loop {
                let read = match reader.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(read) => read,
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                };
                read_at.set(Instant::now());
                let bytes = &chunk[..read];
                lines.push(bytes, &mut each);
                if let Some(record) = &sinks.record {
                    record.partial(&lines.pending(), read_at.get());
                }
                if !sinks.json && !cfg!(windows) {
                    let _ = io::stderr().lock().write_all(bytes);
                }
            }
            lines.finish(&mut each);
            if let Some(record) = &sinks.record {
                record.output_closed();
            }
        })
        .ok()
}

/// Splits a byte stream into lines without their endings.
#[derive(Default)]
struct Lines {
    pending: Vec<u8>,
    /// Whether the line under way was already handed on in part, so the ending that closes it
    /// right after a piece closes no empty line.
    cut: bool,
}

impl Lines {
    /// Hands each line `bytes` completes to `each`, and a piece of a line that reaches
    /// [`MAX_PENDING`] however the reads split it; the rest waits for the next bytes.
    fn push(&mut self, bytes: &[u8], each: &mut impl FnMut(&str)) {
        let mut rest = bytes;
        loop {
            // A piece leaves at most a partial character and a `\r`, so there is always room.
            let room = MAX_PENDING - self.pending.len();
            match rest.iter().position(|&byte| byte == b'\n') {
                Some(at) if at < room => {
                    self.pending.extend_from_slice(&rest[..at]);
                    self.close_line(each);
                    rest = &rest[at + 1..];
                }
                _ if rest.len() >= room => {
                    self.pending.extend_from_slice(&rest[..room]);
                    let end = piece_end(&self.pending);
                    each(&String::from_utf8_lossy(&self.pending[..end]));
                    self.pending.drain(..end);
                    self.cut = true;
                    rest = &rest[room..];
                }
                _ => {
                    self.pending.extend_from_slice(rest);
                    return;
                }
            }
        }
    }

    /// The start of the line under way, which no ending has closed yet; empty when none is.
    fn pending(&self) -> Cow<'_, str> {
        String::from_utf8_lossy(&self.pending)
    }

    /// Hands on the last line, which no line ending closed.
    fn finish(&mut self, each: &mut impl FnMut(&str)) {
        if !self.pending.is_empty() {
            self.close_line(each);
        }
    }

    /// Hands on the line `pending` holds, unless it is only the ending of a line already
    /// handed on in pieces.
    fn close_line(&mut self, each: &mut impl FnMut(&str)) {
        if !(self.cut && matches!(self.pending.as_slice(), [] | [b'\r'])) {
            let line = self.pending.strip_suffix(b"\r").unwrap_or(&self.pending);
            each(&String::from_utf8_lossy(line));
        }
        self.pending.clear();
        self.cut = false;
    }
}

/// Where a piece of `pending` ends: before a `\r` that may open a line ending, and before a
/// character whose last bytes have not arrived yet.
fn piece_end(pending: &[u8]) -> usize {
    let end = pending.len() - usize::from(pending.ends_with(b"\r"));
    // An unfinished character's lead byte sits at most three bytes before the end; with no
    // lead byte among the last three, the last character is whole.
    let lead = (end.saturating_sub(3)..end)
        .rev()
        .find(|&at| pending[at] & 0b1100_0000 != 0b1000_0000);
    let Some(lead) = lead else { return end };
    let width = match pending[lead] {
        0xC0..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF7 => 4,
        _ => return end,
    };
    if lead + width > end { lead } else { end }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::io::{self, Read};
    use std::sync::mpsc;
    use std::time::Instant;

    use super::{Lines, MAX_PENDING, READ_CHUNK, Sinks, forward};
    use crate::agent::app_process::{AppProcesses, OUTPUT_GRACE, exited_with};

    fn split(chunks: &[&[u8]]) -> Vec<String> {
        let mut lines = Lines::default();
        let mut seen = Vec::new();
        let mut each = |line: &str| seen.push(line.to_owned());
        for chunk in chunks {
            lines.push(chunk, &mut each);
        }
        lines.finish(&mut each);
        seen
    }

    #[test]
    fn lines_are_split_across_chunks_without_their_endings() {
        assert_eq!(
            split(&[b"thread 'main' pan", b"icked\r\ncount\n\nlast"]),
            ["thread 'main' panicked", "count", "", "last"]
        );
    }

    #[test]
    fn a_line_that_is_not_utf8_is_kept_and_the_next_one_still_read() {
        assert_eq!(split(&[b"a\xffb\nnext\n"]), ["a\u{fffd}b", "next"]);
    }

    /// Fed in the reader's own chunk size.
    fn split_read(bytes: &[u8]) -> Vec<String> {
        split(&bytes.chunks(READ_CHUNK).collect::<Vec<&[u8]>>())
    }

    #[test]
    fn a_line_past_the_bound_is_handed_on_in_pieces() {
        let mut stream = vec![b'x'; MAX_PENDING + 10];
        stream.extend_from_slice(b"\n\nnext\n");
        let seen = split_read(&stream);
        assert_eq!(
            seen.iter().map(String::len).collect::<Vec<usize>>(),
            [MAX_PENDING, 10, 0, 4],
            "the empty line after the long one is its own"
        );
    }

    #[test]
    fn a_piece_ends_after_a_whole_character_and_before_a_carriage_return() {
        // The bound falls after `arrived` bytes of the character: a whole one stays in the
        // piece, an unfinished one opens the next.
        for character in ["é", "€", "😀"] {
            for arrived in 1..=character.len() {
                let before = MAX_PENDING - arrived;
                let mut stream = vec![b'x'; before];
                stream.extend_from_slice(format!("{character} and more\n").as_bytes());
                let seen = split_read(&stream);
                let (piece, rest) = if arrived == character.len() {
                    (MAX_PENDING, " and more".to_owned())
                } else {
                    (before, format!("{character} and more"))
                };
                assert_eq!(seen[0].len(), piece, "{character} after {arrived} bytes");
                assert_eq!(seen[1], rest, "{character} after {arrived} bytes");
            }
        }
        let mut stream = vec![b'x'; MAX_PENDING];
        stream.extend_from_slice(b"y\n");
        assert_eq!(
            split_read(&stream)[0].len(),
            MAX_PENDING,
            "an ASCII byte ends a piece"
        );

        let mut stream = vec![b'x'; MAX_PENDING - 1];
        stream.extend_from_slice(b"\r\nnext\n");
        let seen = split_read(&stream);
        assert_eq!(
            seen.len(),
            2,
            "the line ending after a piece closes no line: {seen:?}"
        );
        assert_eq!(seen[0].len(), MAX_PENDING - 1, "the piece keeps no `\\r`");
        assert_eq!(seen[1], "next");
    }

    #[test]
    fn a_stream_that_ends_after_a_piece_closes_no_empty_line() {
        let mut stream = vec![b'x'; MAX_PENDING - 1];
        stream.push(b'\r');
        assert_eq!(
            split_read(&stream)
                .iter()
                .map(String::len)
                .collect::<Vec<usize>>(),
            [MAX_PENDING - 1]
        );
    }

    #[test]
    fn a_long_line_is_cut_however_the_reads_split_it() {
        let mut stream = vec![b'x'; MAX_PENDING + 2000];
        stream.push(b'\n');
        let (first, second) = stream.split_at(60_000);
        assert_eq!(
            split(&[first, second])
                .iter()
                .map(String::len)
                .collect::<Vec<usize>>(),
            [MAX_PENDING, 2000]
        );
    }

    #[test]
    fn a_line_that_reaches_the_bound_is_cut_however_its_ending_arrives() {
        let mut stream = vec![b'x'; MAX_PENDING - 2];
        // The first two bytes of `€`: the bound falls inside a character the line never ends.
        stream.extend_from_slice(&[0xE2, 0x82, b'\n']);
        let expected = [MAX_PENDING - 2, '\u{FFFD}'.len_utf8()];
        for seen in [split(&[&stream]), split_read(&stream)] {
            assert_eq!(
                seen.iter().map(String::len).collect::<Vec<usize>>(),
                expected,
                "the same lines whether the ending comes in the bound's read or the next"
            );
        }
    }

    #[test]
    fn a_piece_goes_out_once_its_bytes_arrive() {
        let mut lines = Lines::default();
        let mut seen = Vec::new();
        lines.push(&vec![b'x'; MAX_PENDING], &mut |line: &str| {
            seen.push(line.len());
        });
        assert_eq!(
            seen,
            [MAX_PENDING],
            "an app that stalls after a long line's first bytes still has them read"
        );
    }

    /// The forwarder reads on past an interrupted read, stops at any other error, and closes
    /// the record's output either way.
    #[test]
    fn the_forwarder_retries_an_interrupted_read_and_stops_at_an_error() {
        struct Reads(VecDeque<io::Result<&'static [u8]>>);
        impl Read for Reads {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                match self.0.pop_front() {
                    Some(Ok(bytes)) => {
                        buf[..bytes.len()].copy_from_slice(bytes);
                        Ok(bytes.len())
                    }
                    Some(Err(error)) => Err(error),
                    None => Ok(0),
                }
            }
        }

        let record = AppProcesses::default().started();
        let reads = Reads(VecDeque::from([
            Err(io::Error::from(io::ErrorKind::Interrupted)),
            Ok(&b"first\n"[..]),
            Err(io::Error::other("the pipe broke")),
            Ok(&b"after the error\n"[..]),
        ]));
        let sinks = Sinks {
            json: false,
            record: Some(record.clone()),
        };
        forward("stderr", reads, sinks)
            .expect("the forwarder starts")
            .join()
            .expect("the forwarder ends without a panic");
        let now = Instant::now();
        record.exited(exited_with(0), now);
        let state = record.state(now);
        assert_eq!(state.stderr, ["first"]);
        assert!(
            !state.running,
            "the output is closed, so the exit counts at once"
        );
    }

    /// A line that is not UTF-8 reaches the record with replacement characters and the lines
    /// after it still arrive; a line longer than the bound reaches it in pieces.
    #[test]
    fn the_forwarder_reads_on_past_a_line_that_is_not_utf8_and_cuts_a_long_line() {
        struct Reads(VecDeque<Vec<u8>>);
        impl Read for Reads {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                let Some(mut bytes) = self.0.pop_front() else {
                    return Ok(0);
                };
                let taken = bytes.len().min(buf.len());
                buf[..taken].copy_from_slice(&bytes[..taken]);
                if taken < bytes.len() {
                    self.0.push_front(bytes.split_off(taken));
                }
                Ok(taken)
            }
        }

        let record = AppProcesses::default().started();
        let mut long = vec![b'x'; MAX_PENDING + 10];
        long.push(b'\n');
        let reads = Reads(VecDeque::from([
            b"bad\xff\n".to_vec(),
            long,
            b"after\n".to_vec(),
        ]));
        let sinks = Sinks {
            json: false,
            record: Some(record.clone()),
        };
        forward("stderr", reads, sinks)
            .expect("the forwarder starts")
            .join()
            .expect("the forwarder ends without a panic");
        let now = Instant::now();
        record.exited(exited_with(0), now);
        let state = record.state(now);
        let lines = state
            .stderr
            .iter()
            .map(|line| (line.chars().next(), line.len()))
            .collect::<Vec<(Option<char>, usize)>>();
        assert_eq!(state.stderr[0], "bad\u{FFFD}");
        assert_eq!(
            lines[1..],
            [
                (Some('x'), flui_protocol::process::MAX_LINE_BYTES),
                (Some('x'), 10),
                (Some('a'), "after".len()),
            ],
            "the long line goes in as a piece at the bound and its rest, each cut to a stored line"
        );
    }

    /// The start of a line the app wrote without an ending, read before the app exited, is the
    /// last line of the state that ends at the grace while the pipe is still open.
    #[test]
    fn a_line_without_an_ending_is_kept_while_the_pipe_stays_open() {
        struct Held {
            first: Option<&'static [u8]>,
            asked: mpsc::Sender<()>,
            release: mpsc::Receiver<()>,
        }
        impl Read for Held {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                if let Some(bytes) = self.first.take() {
                    buf[..bytes.len()].copy_from_slice(bytes);
                    return Ok(bytes.len());
                }
                let _ = self.asked.send(());
                let _ = self.release.recv();
                Ok(0)
            }
        }

        let record = AppProcesses::default().started();
        let (asked, asked_rx) = mpsc::channel();
        let (release, release_rx) = mpsc::channel();
        let reader = Held {
            first: Some(b"fatal: no newline"),
            asked,
            release: release_rx,
        };
        let sinks = Sinks {
            json: false,
            record: Some(record.clone()),
        };
        let forwarder = forward("stderr", reader, sinks).expect("the forwarder starts");
        asked_rx
            .recv()
            .expect("the forwarder reads again after the line's start");
        let at = Instant::now();
        record.exited(exited_with(1), at);
        let state = record.state(at + OUTPUT_GRACE);
        assert!(!state.running, "the grace passed with the pipe held open");
        assert_eq!(state.stderr, ["fatal: no newline"]);
        release.send(()).expect("the forwarder still reads");
        forwarder
            .join()
            .expect("the forwarder ends without a panic");
    }
}
