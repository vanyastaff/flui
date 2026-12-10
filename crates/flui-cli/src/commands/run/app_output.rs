//! The app's piped output streams, read while it runs.
//!
//! In `--json` mode each line goes out as `run.app.log {stream, line}`. A stream piped only so
//! that the run keeps its lines (standard error, for `app.process`) is written on to the run's
//! own standard error as it arrives, byte for byte, so a person sees what an inherited stream
//! would have shown. Either way each line of a watched stream goes to the process's
//! [`ProcessRecord`].
//!
//! A stream is read to its end whatever it holds: a line that is not UTF-8 is converted with
//! replacement characters, and one longer than [`MAX_PENDING`] is handed on in pieces, so the
//! reader never stops early and leaves the app blocked on a full pipe.

use std::io::{self, Read, Write as _};
use std::thread::JoinHandle;

use crate::agent::app_process::ProcessRecord;
use crate::ui;

/// The most bytes of a line kept before it is handed on as a piece.
const MAX_PENDING: usize = 64 << 10;

/// Where a forwarded stream goes.
pub(super) struct Sinks {
    /// Emit each line as `run.app.log`; otherwise write the bytes on to the run's standard error.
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
            let mut each = |line: &str| {
                if sinks.json {
                    ui::emit(
                        "run.app.log",
                        &serde_json::json!({ "stream": stream, "line": line }),
                    );
                }
                if let Some(record) = &sinks.record {
                    record.line(line);
                }
            };
            let mut chunk = [0_u8; 8 << 10];
            loop {
                let read = match reader.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(read) => read,
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                };
                let bytes = &chunk[..read];
                if !sinks.json {
                    // A run whose own standard error is gone still reads the app's to its end.
                    let _ = io::stderr().lock().write_all(bytes);
                }
                lines.push(bytes, &mut each);
            }
            lines.finish(&mut each);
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
    /// Hands each line `bytes` completes to `each`; the rest waits for the next bytes.
    fn push(&mut self, bytes: &[u8], each: &mut impl FnMut(&str)) {
        let mut rest = bytes;
        while let Some(at) = rest.iter().position(|&byte| byte == b'\n') {
            self.pending.extend_from_slice(&rest[..at]);
            if !(self.cut && self.pending.is_empty()) {
                self.hand_on(each);
            }
            self.cut = false;
            rest = &rest[at + 1..];
        }
        self.pending.extend_from_slice(rest);
        if self.pending.len() >= MAX_PENDING {
            self.hand_on(each);
            self.cut = true;
        }
    }

    /// Hands on the last line, which no line ending closed.
    fn finish(&mut self, each: &mut impl FnMut(&str)) {
        if !self.pending.is_empty() {
            self.hand_on(each);
        }
    }

    fn hand_on(&mut self, each: &mut impl FnMut(&str)) {
        let line = self.pending.strip_suffix(b"\r").unwrap_or(&self.pending);
        each(&String::from_utf8_lossy(line));
        self.pending.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::{Lines, MAX_PENDING};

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

    #[test]
    fn a_line_past_the_bound_is_handed_on_in_pieces() {
        let long = vec![b'x'; MAX_PENDING + 10];
        let seen = split(&[&long, b"\nnext\n", &long, b"tail\n"]);
        assert_eq!(
            seen.iter().map(String::len).collect::<Vec<usize>>(),
            [MAX_PENDING + 10, 4, MAX_PENDING + 10, 4]
        );
    }
}
