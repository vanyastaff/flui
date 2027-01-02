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
//! A stream is read to its end whatever it holds ([`Lines`]).

use std::cell::Cell;
use std::io::{self, Read, Write as _};
use std::thread::JoinHandle;
use std::time::Instant;

use crate::agent::app_process::ProcessRecord;
use crate::output_lines::{Lines, READ_CHUNK};
use crate::ui;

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

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::io::{self, Read};
    use std::sync::mpsc;
    use std::time::Instant;

    use super::{Sinks, forward};
    use crate::agent::app_process::{AppProcesses, OUTPUT_GRACE, exited_with};
    use crate::output_lines::MAX_PENDING;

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
        struct GatedOutput {
            first: Option<&'static [u8]>,
            asked: mpsc::Sender<()>,
            release: mpsc::Receiver<()>,
        }
        impl Read for GatedOutput {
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
        let reader = GatedOutput {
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
