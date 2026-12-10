//! The app's piped output streams, read while it runs.
//!
//! In `--json` mode each line goes out as `run.app.log {stream, line}`. A stream piped only so
//! that the run keeps its lines (standard error, for `app.process`) is written on to the run's
//! own standard error as it arrives: byte for byte on Unix, so a line still under way shows at
//! once, and line by line on Windows, whose console refuses bytes that are not UTF-8. Either way
//! each line of a watched stream goes to the process's [`ProcessRecord`], which learns when the
//! stream ends.
//!
//! A stream is read to its end whatever it holds: a line that is not UTF-8 is converted with
//! replacement characters, and one longer than [`MAX_PENDING`] is handed on in pieces, each cut
//! after a whole character, so the reader never stops early and leaves the app blocked on a full
//! pipe.

use std::io::{self, Read, Write as _};
use std::thread::JoinHandle;

use crate::agent::app_process::ProcessRecord;
use crate::ui;

/// The most bytes of a line kept before it is handed on as a piece.
const MAX_PENDING: usize = 64 << 10;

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
            let mut each = |line: &str| {
                if sinks.json {
                    ui::emit(
                        "run.app.log",
                        &serde_json::json!({ "stream": stream, "line": line }),
                    );
                } else if cfg!(windows) {
                    // A run whose own standard error is gone still reads the app's to its end.
                    let _ = writeln!(io::stderr().lock(), "{line}");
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
                if !sinks.json && !cfg!(windows) {
                    let _ = io::stderr().lock().write_all(bytes);
                }
                lines.push(bytes, &mut each);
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
    /// Hands each line `bytes` completes to `each`; the rest waits for the next bytes.
    fn push(&mut self, bytes: &[u8], each: &mut impl FnMut(&str)) {
        let mut rest = bytes;
        while let Some(at) = rest.iter().position(|&byte| byte == b'\n') {
            self.pending.extend_from_slice(&rest[..at]);
            if self.cut && matches!(self.pending.as_slice(), [] | [b'\r']) {
                self.pending.clear();
            } else {
                let line = self.pending.strip_suffix(b"\r").unwrap_or(&self.pending);
                each(&String::from_utf8_lossy(line));
                self.pending.clear();
            }
            self.cut = false;
            rest = &rest[at + 1..];
        }
        self.pending.extend_from_slice(rest);
        if self.pending.len() >= MAX_PENDING {
            let end = piece_end(&self.pending);
            each(&String::from_utf8_lossy(&self.pending[..end]));
            self.pending.drain(..end);
            self.cut = true;
        }
    }

    /// Hands on the last line, which no line ending closed.
    fn finish(&mut self, each: &mut impl FnMut(&str)) {
        if !self.pending.is_empty() {
            let line = self.pending.strip_suffix(b"\r").unwrap_or(&self.pending);
            each(&String::from_utf8_lossy(line));
            self.pending.clear();
        }
    }
}

/// Where a piece of `pending` ends: before a `\r` that may open a line ending, and before a
/// character whose last bytes have not arrived yet.
fn piece_end(pending: &[u8]) -> usize {
    let end = pending.len() - usize::from(pending.ends_with(b"\r"));
    // The lead byte of the last character starts at most three bytes before the end.
    let lead = (end.saturating_sub(4)..end)
        .rev()
        .find(|&at| pending[at] & 0b1100_0000 != 0b1000_0000);
    let Some(lead) = lead else { return end };
    let width = match pending[lead] {
        0xC0..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF7 => 4,
        _ => 1,
    };
    if lead + width > end { lead } else { end }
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

    /// Fed in the reader's own chunk size.
    fn split_read(bytes: &[u8]) -> Vec<String> {
        split(&bytes.chunks(8 << 10).collect::<Vec<&[u8]>>())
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
        let mut stream = vec![b'x'; MAX_PENDING - 1];
        stream.extend_from_slice("é and more\n".as_bytes());
        let seen = split_read(&stream);
        assert_eq!(seen[0].len(), MAX_PENDING - 1);
        assert_eq!(seen[1], "é and more");

        let mut stream = vec![b'x'; MAX_PENDING - 1];
        stream.extend_from_slice(b"\r\nnext\n");
        let seen = split_read(&stream);
        assert_eq!(
            seen.len(),
            2,
            "the line ending after a piece closes no line: {seen:?}"
        );
        assert_eq!(seen[1], "next");
    }
}
