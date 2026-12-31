//! A caret stepped to a side of the screen, over lines whose text turns.

use std::ops::Range;

use flui_foundation::TextDirection::{self, Ltr, Rtl};
use flui_painting::TextSizing;
use flui_painting::text_boundaries::{
    graphemes, next_grapheme_boundary, next_word_start, previous_grapheme_boundary,
    previous_word_start,
};
use flui_painting::typography::{LineSide, TextPosition, TextSpan, TextStyle};
use flui_painting::{FontCollection, LongTextPainter, TextContext, TextMeasurement, TextPainter};

/// Texts that turn: words of both directions, numbers in right-to-left text, a line that starts
/// or ends against its direction, breaks and an empty line between such lines, a carriage return,
/// lines of one direction long enough to wrap, an indented word after a number, and paragraphs that
/// read one way beside blank ones, numbers and paragraphs that read the other.
const TEXTS: [&str; 19] = [
    "one two",
    "\u{5D0}\u{5D1}\u{5D2} \u{5D3}\u{5D4}",
    "abc \u{5D0}\u{5D1}\u{5D2} def",
    "\u{5D0}\u{5D1}\u{5D2} abc \u{5D3}\u{5D4}",
    "\u{5D0}\u{5D1} 123 \u{5D2}\u{5D3} x",
    "abc \u{5D0}\u{5D1}\u{5D2}",
    "abc \u{5D0}\u{5D1}\n\u{5D2}\u{5D3} def\n\n\u{5D4}\u{5D5} 1 k\nxyz \u{5D6}",
    "e\u{301} \u{1F1FA}\u{1F1F8} \u{5D0}\u{5B8}\u{5D1} fi",
    "one \u{5D0}\u{5D1}\u{5D2} two \u{5D3}\u{5D4}\u{5D5} three \u{5D6}\u{5D7}\u{5D8} four",
    "abc\r\nxyz",
    "one two three four five six",
    "\u{5D0}\u{5D1}\u{5D2}\u{5D3}\u{5D4} \u{5D5}\u{5D6}\u{5D7}\u{5D8} \u{5D9}\u{5DB}\u{5DC}\u{5DE} \u{5E0}\u{5E1}\u{5E2}\u{5E4}",
    "\u{5D0}\u{5D1} 123\nabc \u{5D0}",
    "abc \u{5D0}\n  \u{5D1}\u{5D2} def",
    "ab\n\ncd\n  \nef",
    "\u{5D0}\u{5D1}\n12\n\u{5D2}\u{5D3}",
    "one two\n\u{5D0}\u{5D1} \u{5D2}\u{5D3}\ntwo three",
    "\u{5D0}\u{5D1}\nab cd\n\n\u{5D2}\u{5D3}",
    "12\n\u{5D0}\u{5D1}\nab \u{5D2}",
];

/// The two painters a field lays its text out in, asked one way.
enum Laid {
    Line(TextPainter),
    Lines(LongTextPainter),
}

impl Laid {
    fn both(text: &str, direction: TextDirection, width: f64) -> [Self; 2] {
        let fonts = FontCollection::new();
        let mut context = TextContext::new(&fonts);
        let style = TextStyle::new().with_font_size(20.0);
        let mut line = TextPainter::new()
            .with_text(TextSpan::styled(text, style.clone()))
            .with_text_direction(direction);
        line.layout(&mut context, 0.0, width).expect("lays out");
        let mut lines = LongTextPainter::new(text, style, direction);
        let sizing = TextSizing::default();
        let mut measurement = TextMeasurement::new(&mut context, &sizing);
        lines
            .layout(&mut measurement, 0.0, width)
            .expect("lays out");
        [Self::Line(line), Self::Lines(lines)]
    }

    fn step(&self, from: TextPosition, side: LineSide, unit: Unit) -> TextPosition {
        match self {
            Self::Line(painter) => painter.step_to_side(from, side, unit),
            Self::Lines(painter) => painter.step_to_side(from, side, unit),
        }
    }

    fn painted_edge(&self, range: Range<usize>, side: LineSide) -> Option<TextPosition> {
        match self {
            Self::Line(painter) => painter.painted_edge(range, side),
            Self::Lines(painter) => painter.painted_edge(range, side),
        }
    }

    fn reading(&self, at: TextPosition) -> TextDirection {
        match self {
            Self::Line(painter) => painter.reading_direction(at),
            Self::Lines(painter) => painter.reading_direction(at),
        }
    }

    /// The direction its lines follow each other in: that of the first paragraph with a letter.
    fn order(&self, text: &str) -> TextDirection {
        let letter = text.find(char::is_alphabetic).expect("a letter");
        self.reading(TextPosition::downstream(letter))
    }

    /// The caret's line and x.
    fn at(&self, position: TextPosition) -> (usize, f64) {
        match self {
            Self::Line(painter) => (
                painter.line_of(position),
                painter.offset_for_caret(position).dx,
            ),
            Self::Lines(painter) => (
                painter.line_of(position),
                painter.offset_for_caret(position).dx,
            ),
        }
    }
}

type Unit = fn(&str, usize, bool) -> usize;

fn character(text: &str, from: usize, on: bool) -> usize {
    if on {
        next_grapheme_boundary(text, from)
    } else {
        previous_grapheme_boundary(text, from)
    }
}

fn word(text: &str, from: usize, on: bool) -> usize {
    if on {
        next_word_start(text, from)
    } else {
        previous_word_start(text, from)
    }
}

const fn sides(direction: TextDirection) -> (LineSide, LineSide) {
    match direction {
        Ltr => (LineSide::Left, LineSide::Right),
        Rtl => (LineSide::Right, LineSide::Left),
    }
}

/// Every place a caret goes from `from` to `side` until it goes no further.
fn walk(laid: &Laid, from: TextPosition, side: LineSide, unit: Unit) -> Vec<TextPosition> {
    let mut places = vec![from];
    while places.len() < 200 {
        let last = *places.last().expect("one place at least");
        let next = laid.step(last, side, unit);
        if laid.at(next) == laid.at(last) {
            return places;
        }
        places.push(next);
    }
    panic!("the caret goes on without an end: {:?}", &places[..20]);
}

/// Each step takes the caret to its side of the line, or to the next line, whatever text is
/// there, and one step goes over one character: from an end of the text to the other the caret
/// comes by every place once, and the same places back.
///
/// Red-check: cross lines by the reading of each paragraph.
/// ```diff
/// src/text_painter/side_step.rs
/// -let base = self.order();
/// +let base = self.reading(line).unwrap_or_else(|| self.direction());
/// ```
/// Red-check: put a caret past a line's end at the text the next line starts with, wherever that is
/// painted.
/// ```diff
/// src/text_painter/side_step.rs
/// -if edge.offset != entry || !past {
/// +if !past {
/// ```
#[test]
fn a_caret_goes_to_its_side_over_text_of_either_direction() {
    for text in TEXTS {
        for direction in [Ltr, Rtl] {
            for width in [f64::INFINITY, 90.0] {
                for laid in Laid::both(text, direction, width) {
                    let what = format!("{text:?} {direction:?} in {width}");
                    let (back, on) = sides(laid.order(text));
                    let start = *walk(&laid, TextPosition::downstream(0), back, character)
                        .last()
                        .expect("one place at least");
                    let there = walk(&laid, start, on, character);
                    for pair in there.windows(2) {
                        let ((line, x), (next, to)) = (laid.at(pair[0]), laid.at(pair[1]));
                        let ahead = if on == LineSide::Right {
                            to > x
                        } else {
                            to < x
                        };
                        assert!(
                            next == line + 1 || (next == line && ahead),
                            "{what}: {pair:?} is ({line}, {x}) to ({next}, {to})"
                        );
                    }
                    let steps = graphemes(text).count();
                    assert!(
                        there.len() > steps,
                        "{what}: {} places for {steps} characters: {there:?}",
                        there.len()
                    );
                    let end = *there.last().expect("one place at least");
                    let mut again = walk(&laid, end, back, character);
                    again.reverse();
                    let at = |places: &[TextPosition]| -> Vec<(usize, f64)> {
                        places.iter().map(|&place| laid.at(place)).collect()
                    };
                    assert_eq!(
                        at(&again),
                        at(&there),
                        "{what}: {there:?} there, {again:?} back"
                    );
                }
            }
        }
    }
}

/// A word key goes to its side too, and stops where the text turns: a word is not left the way
/// it was entered. A text of one direction is stepped by its words alone.
///
/// Red-check: go by words past the place where the text turns.
/// ```diff
/// src/text_painter/side_step.rs
/// -TextPosition::upstream(run.text.end)
/// +TextPosition::upstream(to)
/// ```
#[test]
fn a_word_step_ends_where_the_text_turns() {
    for text in TEXTS {
        for direction in [Ltr, Rtl] {
            for laid in Laid::both(text, direction, f64::INFINITY) {
                let what = format!("{text:?} {direction:?}");
                let (back, on) = sides(laid.order(text));
                let first = |from, side| {
                    let characters = walk(&laid, from, side, character);
                    *characters.last().expect("one place at least")
                };
                let start = first(TextPosition::downstream(0), back);
                let end = first(start, on);
                for (from, side, to) in [(start, on, end), (end, back, start)] {
                    let words = walk(&laid, from, side, word);
                    for pair in words.windows(2) {
                        let ((line, x), (next, to)) = (laid.at(pair[0]), laid.at(pair[1]));
                        let ahead = if side == LineSide::Right {
                            to > x
                        } else {
                            to < x
                        };
                        assert!(next != line || ahead, "{what}: {pair:?}");
                    }
                    let last = *words.last().expect("one place at least");
                    assert_eq!(laid.at(last), laid.at(to), "{what}: {words:?}");
                }
            }
        }
    }

    // `abc `, three Hebrew letters, ` def`, shown with the letters from right to left.
    let text = TEXTS[2];
    let [laid, _] = Laid::both(text, Ltr, f64::INFINITY);
    let right = walk(&laid, TextPosition::downstream(0), LineSide::Right, word);
    // Byte 4 ends `abc ` on the left of the letters and starts them on their right.
    assert_eq!(
        right,
        [
            TextPosition::downstream(0),
            TextPosition::upstream(4),
            TextPosition::downstream(4),
            TextPosition::downstream(11),
            TextPosition::upstream(14),
        ]
    );
}

/// Text that reads one way goes on that way in an application of the other direction: past the
/// right end of an English line comes the next one, and past its left end the one before.
///
/// Red-check: cross lines by the direction of the application.
/// ```diff
/// src/text_painter/side_step.rs
/// -let base = self.order();
/// +let base = self.direction();
/// ```
#[test]
fn a_paragraph_that_reads_one_way_goes_on_that_way() {
    let english = "one two three\nfour, 5";
    let hebrew = "\u{5D0}\u{5D1} \u{5D2}\u{5D3}\u{5D4} \u{5D5}\n\u{5D6}\u{5D7}";
    for (text, own, other) in [(english, Ltr, Rtl), (hebrew, Rtl, Ltr)] {
        for width in [f64::INFINITY, 60.0] {
            for laid in Laid::both(text, other, width) {
                let what = format!("{text:?} in {width}");
                let end_of_first = text.find('\n').expect("two lines");
                let (back, on) = sides(own);
                let end = TextPosition::upstream(end_of_first);
                let next = laid.step(end, on, character);
                assert_eq!(next, TextPosition::downstream(end_of_first + 1), "{what}");
                let before = laid.step(next, back, character);
                assert_eq!(before, end, "{what}");
                for offset in [0, end_of_first, text.len()] {
                    let at = TextPosition::downstream(offset);
                    assert_eq!(laid.reading(at), own, "{what} at {offset}");
                }
            }
        }
    }
    for (text, reads) in [("", Rtl), ("- ", Rtl), ("12", Ltr), ("ab \u{5D0}", Rtl)] {
        for laid in Laid::both(text, Rtl, f64::INFINITY) {
            let at = TextPosition::downstream(0);
            assert_eq!(laid.reading(at), reads, "{text:?} in right-to-left text");
        }
    }
}

/// The end of a range on a side is at a character of the range, though the next one along the
/// screen, of the other direction, stands at the same place. A range over a break has none.
///
/// Red-check: answer for the whole line.
/// ```diff
/// src/parley_text/caret.rs
/// -.then(|| line.edge(&range, side))
/// +.then(|| line.edge(&(line.text_start..line.text_end), side))
/// ```
#[test]
fn the_painted_end_of_a_range_is_its_own() {
    let text = "abc \u{5D0}\u{5D1}\u{5D2} def\nxyz";
    for laid in Laid::both(text, Ltr, f64::INFINITY) {
        let edges = |range: Range<usize>| {
            (
                laid.painted_edge(range.clone(), LineSide::Left),
                laid.painted_edge(range, LineSide::Right),
            )
        };
        let (up, down) = (TextPosition::upstream, TextPosition::downstream);
        assert_eq!(edges(0..4), (Some(down(0)), Some(up(4))));
        assert_eq!(edges(6..10), (Some(up(10)), Some(down(6))));
        assert_eq!(edges(16..17), (Some(down(16)), Some(up(17))));
        assert_eq!(edges(0..15), (None, None), "over the break");
        assert_eq!(edges(3..17), (None, None), "over two lines");
    }
}

/// A paragraph that turns reads the application's way on each of its lines, one of a single
/// Hebrew word included.
///
/// Red-check: read each line by itself.
/// ```diff
/// src/parley_text/caret.rs
/// -matches!(&self.shaping.text[between], "" | "\u{2028}")
/// +false
/// ```
#[test]
fn a_wrapped_paragraph_reads_one_way_on_every_line() {
    let text = TEXTS[8];
    for laid in Laid::both(text, Ltr, 45.0) {
        let last = laid.at(TextPosition::downstream(text.len())).0;
        assert!(last >= 4, "a line for each word: {last}");
        for cluster in graphemes(text) {
            let at = TextPosition::downstream(cluster.start);
            assert_eq!(laid.reading(at), Ltr, "at {cluster:?}");
        }
    }
}

/// The lines of a text follow each other as its first paragraph with a letter reads, a number
/// above it aside, and past a paragraph that reads the other way.
///
/// Red-check: take the first paragraph, whatever it holds.
/// ```diff
/// src/text_painter/side_step.rs
/// -.find(char::is_alphabetic)
/// +.find(|_: char| true)
/// ```
#[test]
fn the_first_paragraph_with_a_letter_orders_the_lines() {
    let text = "12\n\u{5D0}\u{5D1}\nab";
    for laid in Laid::both(text, Ltr, f64::INFINITY) {
        let places = walk(&laid, TextPosition::upstream(2), LineSide::Left, character);
        let last = places.last().expect("one place at least");
        assert_eq!(laid.at(*last).0, 2, "{places:?}");
    }
}

/// Nothing is painted of an empty range, inside a character of two code points included, and a line
/// that U+2028 ends is of one paragraph with the next.
///
/// Red-check: answer an empty range.
/// ```diff
/// src/parley_text/caret.rs
/// -(!range.is_empty() && range.end <= line.line.text_end)
/// +(range.end <= line.line.text_end)
/// ```
/// Red-check: end a paragraph at U+2028.
/// ```diff
/// src/parley_text/caret.rs
/// -matches!(&self.shaping.text[between], "" | "\u{2028}")
/// +matches!(&self.shaping.text[between], "")
/// ```
#[test]
fn an_empty_range_and_a_line_separator() {
    for laid in Laid::both("e\u{301}ab", Ltr, f64::INFINITY) {
        for at in 0..=3 {
            assert_eq!(laid.painted_edge(at..at, LineSide::Left), None, "at {at}");
        }
    }
    for (between, reads) in [("\u{2028}", Ltr), ("\n", Rtl), ("\u{2029}", Rtl)] {
        let text = format!("ab{between}\u{5D0}\u{5D1}");
        for laid in Laid::both(&text, Ltr, f64::INFINITY) {
            let last = TextPosition::downstream(text.len());
            assert_eq!(laid.reading(last), reads, "after {between:?}");
        }
    }
}

/// A long text laid out in several blocks answers what one layout of it does.
///
/// Red-check: answer in the bytes of the block.
/// ```diff
/// src/text_painter/long_text/query.rs
/// -let within = range.start - block.start..range.end.checked_sub(block.start)?;
/// +let within = range.clone();
/// ```
#[test]
fn a_text_of_several_blocks_steps_as_one() {
    let text = ["abc \u{5D0}\u{5D1} de", "one two", "\u{5D2}\u{5D3} 12", ""].join("\n");
    let text = [text.as_str(); 8].join("\n");
    let [one, several] = Laid::both(&text, Ltr, f64::INFINITY);
    for cluster in graphemes(&text) {
        let start = TextPosition::downstream(cluster.start);
        assert_eq!(one.reading(start), several.reading(start), "{cluster:?}");
        for side in [LineSide::Left, LineSide::Right] {
            for from in [start, TextPosition::upstream(cluster.start)] {
                for unit in [character as Unit, word] {
                    let (to, same) = (one.step(from, side, unit), several.step(from, side, unit));
                    assert_eq!(to, same, "{from:?} to {side:?}");
                }
            }
            let edges = |laid: &Laid| laid.painted_edge(cluster.clone(), side);
            assert_eq!(edges(&one), edges(&several), "{cluster:?} on {side:?}");
        }
    }
}
