//! A child's output as lines: read whole whatever it holds.
//!
//! A line that is not UTF-8 is converted with replacement characters, and one longer than
//! [`MAX_PENDING`] is handed on in pieces, each cut after a whole character, so a reader never
//! stops early and leaves the child blocked on a full pipe.

use std::borrow::Cow;

/// The most bytes of a line kept before it is handed on as a piece.
pub(crate) const MAX_PENDING: usize = 64 << 10;

/// The most bytes one read of a stream takes.
pub(crate) const READ_CHUNK: usize = 8 << 10;

/// Splits a byte stream into lines without their endings.
#[derive(Default)]
pub(crate) struct Lines {
    pending: Vec<u8>,
    /// Whether the line under way was already handed on in part, so the ending that closes it
    /// right after a piece closes no empty line.
    cut: bool,
}

impl Lines {
    /// Hands each line `bytes` completes to `each`, and a piece of a line that reaches
    /// [`MAX_PENDING`] however the reads split it; the rest waits for the next bytes.
    pub(crate) fn push(&mut self, bytes: &[u8], each: &mut impl FnMut(&str)) {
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

    /// The start of the line under way as [`finish`](Self::finish) would hand it on if the
    /// stream ended here; empty when none is, and for a line under way that is empty itself.
    pub(crate) fn pending(&self) -> Cow<'_, str> {
        self.closing()
            .map_or(Cow::Borrowed(""), String::from_utf8_lossy)
    }

    /// Hands on the last line, which no line ending closed.
    pub(crate) fn finish(&mut self, each: &mut impl FnMut(&str)) {
        if !self.pending.is_empty() {
            self.close_line(each);
        }
    }

    /// Hands on the line `pending` holds, unless it is only the ending of a line already
    /// handed on in pieces.
    fn close_line(&mut self, each: &mut impl FnMut(&str)) {
        if let Some(line) = self.closing() {
            each(&String::from_utf8_lossy(line));
        }
        self.pending.clear();
        self.cut = false;
    }

    /// The line `pending` closes as, without its `\r`; `None` when it is only the ending of a
    /// line already handed on in pieces.
    fn closing(&self) -> Option<&[u8]> {
        if self.cut && matches!(self.pending.as_slice(), [] | [b'\r']) {
            return None;
        }
        Some(self.pending.strip_suffix(b"\r").unwrap_or(&self.pending))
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
    use super::{Lines, MAX_PENDING, READ_CHUNK};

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
    fn the_line_under_way_is_what_the_end_of_the_stream_would_hand_on() {
        let mut lines = Lines::default();
        let mut stream = vec![b'x'; MAX_PENDING - 1];
        stream.push(b'\r');
        lines.push(&stream, &mut |_: &str| {});
        assert_eq!(
            lines.pending(),
            "",
            "the `\\r` a piece left behind is no line under way"
        );

        let mut lines = Lines::default();
        lines.push(b"open\r", &mut |_: &str| {});
        assert_eq!(
            lines.pending(),
            "open",
            "a line under way shows without the `\\r` its end would drop"
        );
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
}
