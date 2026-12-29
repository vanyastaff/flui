//! [`Marks`]: the misspelled words of a text that is edited, by lines, so that an edit
//! asks again for the lines it touched (ADR-0566 §3).

use std::ops::Range;

use flui_foundation::TextEdit;
use smallvec::SmallVec;

/// The most bytes a request holds, but for a word that is longer.
const REQUEST: usize = 4096;

/// A line is one piece up to this many bytes; a longer one is cut after a space.
const PIECE: usize = 1024;

/// Where a long line is cut with no harm to a word: at a space, or at the stops of a script that
/// writes none.
const STOPS: [char; 6] = [' ', '\n', '\u{3000}', '。', '、', '，'];

/// A text cut into pieces, each with the words in it that are misspelled as far as is known.
///
/// One request is out at a time. While a piece waits for its answer it keeps the marks an edit
/// did not touch, so that they stand still while the user types beside them.
#[derive(Debug, Default)]
pub(super) struct Marks {
    text: String,
    pieces: Vec<Piece>,
}

/// A line with its break, or a part of one that is long.
#[derive(Debug)]
struct Piece {
    len: usize,
    state: State,
    /// The words that are misspelled, by the bytes of the piece, in their order.
    words: SmallVec<[Range<usize>; 1]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// Not checked since it last changed.
    Open,
    /// Out in the request, which holds it from this byte on.
    Asked(usize),
    Checked,
}

impl Marks {
    /// Follow the text to `text`, and say whether it is another. The pieces it changed in are
    /// open again.
    pub(super) fn set_text(&mut self, text: &str) -> bool {
        let Some(edit) = TextEdit::between(&self.text, text) else {
            return false;
        };
        let (pieces, bytes) = self.touched(&edit.removed);
        let grown = edit.removed.start..edit.removed.start + edit.inserted;
        // What the edit did not touch is misspelled still, further on by what was typed.
        let mut kept = self.pieces[pieces.clone()]
            .iter()
            .scan(bytes.start, |from, piece| {
                let start = *from;
                *from += piece.len;
                Some((start, &piece.words))
            })
            .flat_map(|(start, words)| words.iter().map(move |word| shifted(word, start)))
            .filter_map(|word| {
                if word.end < edit.removed.start {
                    Some(word)
                } else if word.start > edit.removed.end {
                    let moved = |at: usize| at - edit.removed.end + grown.end;
                    Some(moved(word.start)..moved(word.end))
                } else {
                    None
                }
            })
            .collect::<Vec<Range<usize>>>()
            .into_iter()
            .peekable();

        self.text
            .replace_range(edit.removed.clone(), &text[grown.clone()]);
        let mut at = bytes.start;
        let until = bytes.end - edit.removed.end + grown.end;
        let mut cut = Vec::new();
        while at < until {
            let len = piece_len(&self.text[at..until]);
            let words = std::iter::from_fn(|| kept.next_if(|word| word.end <= at + len))
                // One that the new cut goes through is of no piece.
                .filter(|word| word.start >= at)
                .map(|word| word.start - at..word.end - at)
                .collect();
            cut.push(Piece {
                len,
                state: State::Open,
                words,
            });
            at += len;
        }
        self.pieces.splice(pieces, cut);
        true
    }

    /// The pieces an edit of `removed` changes, and the bytes they hold: those it reaches into or
    /// up to, since a word beside it may go on, but not a line that ended before it.
    fn touched(&self, removed: &Range<usize>) -> (Range<usize>, Range<usize>) {
        let ends_before = |end: usize| {
            end < removed.start || self.text[..end].ends_with('\n') && end == removed.start
        };
        let mut first = 0;
        let mut start = 0;
        while let Some(piece) = self.pieces.get(first)
            && ends_before(start + piece.len)
        {
            start += piece.len;
            first += 1;
        }
        let (mut last, mut end) = (first, start);
        while let Some(piece) = self.pieces.get(last)
            && end <= removed.end
        {
            end += piece.len;
            last += 1;
        }
        (first..last, start..end)
    }

    /// Every piece is to be checked again: what is right has changed.
    pub(super) fn reopen(&mut self) {
        for piece in &mut self.pieces {
            piece.state = State::Open;
        }
    }

    /// The text to check next: from the piece that holds `caret` on, around the end of the text.
    /// `None` where nothing is open. Not called while an earlier request waits for its answer.
    pub(super) fn ask(&mut self, caret: usize) -> Option<String> {
        let mut open = None;
        let mut at = 0;
        for (index, piece) in self.pieces.iter().enumerate() {
            let start = at;
            at += piece.len;
            if piece.state != State::Open {
                continue;
            }
            if at > caret || (at == caret && at == self.text.len()) {
                open = Some((index, start));
                break;
            }
            open.get_or_insert((index, start));
        }
        let (first, start) = open?;
        let mut len = 0;
        for piece in &mut self.pieces[first..] {
            if piece.state != State::Open || (len > 0 && len + piece.len > REQUEST) {
                break;
            }
            piece.state = State::Asked(len);
            len += piece.len;
        }
        Some(self.text[start..start + len].to_owned())
    }

    /// The answer to the last [`ask`](Self::ask): the misspelled `words` of its text, in their
    /// order. A piece that changed since keeps what it has. Says whether a mark came or went, but
    /// for that of a word that ends at `written`.
    pub(super) fn answer(&mut self, words: &[Range<usize>], written: Option<usize>) -> bool {
        let mut changed = false;
        let mut at = 0;
        let mut is_cut = false;
        for piece in &mut self.pieces {
            let start = at;
            at += piece.len;
            let text = &self.text[start..at];
            let was_cut = std::mem::replace(&mut is_cut, !text.ends_with(STOPS));
            let State::Asked(from) = piece.state else {
                continue;
            };
            // A stretch longer than a piece is an address, a key or other data: what is left of it
            // on either side of a cut is no word.
            let first = if was_cut {
                text.find(STOPS).unwrap_or(text.len())
            } else {
                0
            };
            let last = if is_cut && at < self.text.len() {
                text.rfind(STOPS).unwrap_or(0)
            } else {
                text.len()
            };
            let next = words.partition_point(|word| word.start < from + first);
            let found: SmallVec<[Range<usize>; 1]> = words[next..]
                .iter()
                .take_while(|word| word.end <= from + last)
                .map(|word| word.start - from..word.end - from)
                .collect();
            let seen = |word: &&Range<usize>| written != Some(start + word.end);
            changed |= !(piece.words.iter().filter(seen)).eq(found.iter().filter(seen));
            piece.words = found;
            piece.state = State::Checked;
        }
        changed
    }

    /// The misspelled words, by the bytes of the text, in their order.
    pub(super) fn words(&self) -> impl Iterator<Item = Range<usize>> {
        self.pieces
            .iter()
            .scan(0, |from, piece| {
                let start = *from;
                *from += piece.len;
                Some((start, &piece.words))
            })
            .flat_map(|(start, words)| words.iter().map(move |word| shifted(word, start)))
    }
}

fn shifted(word: &Range<usize>, by: usize) -> Range<usize> {
    word.start + by..word.end + by
}

/// How many bytes the piece at the start of `text`, which is not empty, has.
fn piece_len(text: &str) -> usize {
    let head = &text[..text.floor_char_boundary(PIECE)];
    if let Some(line) = head.find('\n') {
        return line + 1;
    }
    if head.len() == text.len() {
        return text.len();
    }
    match head.rmatch_indices(STOPS).next() {
        Some((at, stop)) => at + stop.len(),
        None => head.len(),
    }
}

#[cfg(test)]
#[expect(
    clippy::single_range_in_vec_init,
    reason = "a list of one word is one range"
)]
mod tests {
    use super::*;

    /// The words of `text` that hold an `x`.
    fn wrong(text: &str) -> Vec<Range<usize>> {
        let mut at = 0;
        let mut found = Vec::new();
        for word in text.split([' ', '\n']) {
            if word.contains('x') {
                found.push(at..at + word.len());
            }
            at += word.len() + 1;
        }
        found
    }

    fn settle(marks: &mut Marks, caret: usize) -> usize {
        let mut asked = 0;
        while let Some(text) = marks.ask(caret) {
            asked += text.len();
            marks.answer(&wrong(&text), None);
        }
        asked
    }

    fn marked(marks: &Marks) -> Vec<Range<usize>> {
        marks.words().collect()
    }

    fn of(text: &str) -> Marks {
        let mut marks = Marks::default();
        marks.set_text(text);
        settle(&mut marks, 0);
        marks
    }

    #[test]
    fn an_edit_asks_for_the_line_it_is_in() {
        let mut marks = of("one x1\ntwo x2\nthree x3");
        marks.set_text("one x1\ntwo! x2\nthree x3");
        assert_eq!(
            marked(&marks),
            [4..6, 12..14, 21..23],
            "the marks move with their words before the answer"
        );
        assert_eq!(marks.ask(0).as_deref(), Some("two! x2\n"));

        // At the start of a line, and at the end of the text after its last break.
        let mut marks = of("one\ntwo\n");
        marks.set_text("one\natwo\n");
        assert_eq!(marks.ask(0).as_deref(), Some("atwo\n"));
        settle(&mut marks, 0);
        marks.set_text("one\natwo\nx");
        assert_eq!(marks.ask(0).as_deref(), Some("x"));

        // A break taken away joins two lines.
        let mut marks = of("one\ntwo\nthree");
        marks.set_text("onetwo\nthree");
        assert_eq!(marks.ask(0).as_deref(), Some("onetwo\n"));
    }

    #[test]
    fn a_word_that_is_typed_on_loses_its_mark_until_it_is_checked() {
        let mut marks = of("ax bx cx");
        marks.set_text("ax bxy cx");
        assert_eq!(marked(&marks), [0..2, 7..9]);
        settle(&mut marks, 0);
        assert_eq!(marked(&marks), [0..2, 3..6, 7..9]);
        marks.set_text("ax bxy zcx");
        assert_eq!(marked(&marks), [0..2, 3..6]);
    }

    #[test]
    fn an_edit_of_a_long_line_asks_for_a_part_of_it() {
        let line = "word ".repeat(PIECE);
        let mut marks = of(&line);
        marks.set_text(&format!("{}x{}", &line[..PIECE * 2], &line[PIECE * 2..]));
        let asked = marks.ask(0).expect("a text to check");
        assert!(asked.len() <= 2 * PIECE && asked.contains('x'), "{asked}");
        marks.answer(&wrong(&asked), None);
        assert_eq!(marks.ask(0), None);
    }

    #[test]
    fn a_stretch_longer_than_a_piece_is_cut_and_has_no_words() {
        let token = "ax-".repeat(PIECE - 9);
        let text = format!("bx {token} cx");
        let mut marks = Marks::default();
        marks.set_text(&text);
        while let Some(asked) = marks.ask(0) {
            assert!(
                asked.len() <= REQUEST,
                "{} bytes in one request",
                asked.len()
            );
            // A checker parts it at its hyphens.
            let mut found = Vec::new();
            for (at, _) in asked.match_indices('x') {
                found.push(at - 1..at + 1);
            }
            marks.answer(&found, None);
        }
        assert_eq!(marked(&marks), [0..2, text.len() - 2..text.len()]);

        // The stops of a script with no spaces cut a line as well as one does.
        let sentence = "看ax吧。";
        let mut marks = Marks::default();
        marks.set_text(&sentence.repeat(PIECE));
        let asked = marks.ask(0).expect("a text to check");
        assert!(asked.ends_with('。') && asked.len() > REQUEST / 2);
        let found: Vec<_> = asked
            .match_indices("ax")
            .map(|(at, _)| at..at + 2)
            .collect();
        marks.answer(&found, None);
        assert_eq!(marked(&marks), found);
    }

    #[test]
    fn a_mark_over_a_place_that_is_cut_later_goes() {
        let mut marks = Marks::default();
        let line = "a ".repeat(PIECE / 2 - 1);
        marks.set_text(&line);
        let _ = marks.ask(0);
        // A checker may mark two words as one.
        marks.answer(&[line.len() - 4..line.len() - 1], None);
        assert_eq!(marks.words().count(), 1);
        marks.set_text(&format!("xx{line}"));
        marks.set_text(&format!("xxxx{line}"));
        marks.set_text(&format!("xxxxxx{line}"));
        assert_eq!(marks.words().count(), 0);
    }

    #[test]
    fn an_answer_says_whether_a_mark_came_or_went() {
        let mut marks = Marks::default();
        marks.set_text("ax b");
        let asked = marks.ask(0).expect("a text to check");
        assert!(marks.answer(&wrong(&asked), None));
        marks.set_text("ax bx");
        let asked = marks.ask(0).expect("a text to check");
        assert!(
            !marks.answer(&wrong(&asked), Some(5)),
            "the new one is still being written"
        );
        assert_eq!(marked(&marks), [0..2, 3..5]);
        marks.reopen();
        let _ = marks.ask(0);
        assert!(marks.answer(&[3..5], None));
    }

    #[test]
    fn an_answer_passes_by_the_line_that_changed_since() {
        let mut marks = Marks::default();
        marks.set_text("ax\nbx\ncx");
        let asked = marks.ask(0).expect("a text to check");
        marks.set_text("ax\nb\ncx");
        marks.answer(&wrong(&asked), None);
        assert_eq!(marked(&marks), [0..2, 5..7]);
        assert_eq!(marks.ask(0).as_deref(), Some("b\n"));
    }

    #[test]
    fn the_line_of_the_caret_comes_first() {
        let long = format!("{}\n", "a ".repeat(REQUEST / 4));
        let text = long.repeat(5);
        let mut marks = Marks::default();
        marks.set_text(&text);
        let caret = long.len() * 3 + 1;
        let first = marks.ask(caret).expect("a text to check");
        assert!(first.len() <= REQUEST);
        marks.answer(&[], None);
        marks.set_text(&format!("{text}x"));
        assert_eq!(marks.ask(text.len() + 1).as_deref(), Some("x"));
    }

    #[test]
    fn marks_after_edits_are_those_of_the_whole_text() {
        let mut state = 0x2545_f491_4f6c_dd1d_u64;
        let mut random = |below: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            usize::try_from(state >> 33).expect("31 bits") % below
        };
        let mut text = String::new();
        let mut marks = Marks::default();
        for _ in 0..3000 {
            let ends = |random: &mut dyn FnMut(usize) -> usize, from: usize| {
                let at = from + random((text.len() - from).min(40) + 1);
                text.ceil_char_boundary(at)
            };
            let start = random(text.len() + 1);
            let start = text.floor_char_boundary(start);
            let end = if random(3) == 0 {
                start
            } else {
                ends(&mut random, start)
            };
            let typed =
                ["", "x", " ", "\n", "aй x", "a\nbx\n", "йх 😀x"][random(7)].repeat(1 + random(3));
            text.replace_range(start..end, &typed);
            if random(200) == 0 {
                text.insert_str(0, &"wx ".repeat(900));
            }
            // An answer to a text of before may come between any two edits.
            if random(2) == 0
                && let Some(asked) = marks.ask(random(text.len() + 1))
            {
                marks.set_text(&text);
                marks.answer(&wrong(&asked), None);
            }
            marks.set_text(&text);
            assert_eq!(marks.text, text);
            assert_eq!(
                marks.pieces.iter().map(|piece| piece.len).sum::<usize>(),
                text.len()
            );
            for word in marks.words() {
                assert!(text.is_char_boundary(word.start) && text.is_char_boundary(word.end));
            }
            if random(10) == 0 {
                settle(&mut marks, 0);
                assert_eq!(marked(&marks), wrong(&text));
            }
        }
    }
}
