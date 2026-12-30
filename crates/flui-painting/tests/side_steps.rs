//! A caret stepped to a side of the screen, over lines whose text turns.

use flui_foundation::TextDirection::{self, Ltr, Rtl};
use flui_painting::TextSizing;
use flui_painting::text_boundaries::{
    graphemes, next_grapheme_boundary, next_word_start, previous_grapheme_boundary,
    previous_word_start,
};
use flui_painting::typography::{LineSide, TextPosition, TextSpan, TextStyle};
use flui_painting::{FontCollection, LongTextPainter, TextContext, TextMeasurement, TextPainter};

/// Texts that turn: words of both directions, numbers in right-to-left text, a line that starts
/// or ends against its direction, breaks and an empty line between such lines.
const TEXTS: [&str; 9] = [
    "one two",
    "\u{5D0}\u{5D1}\u{5D2} \u{5D3}\u{5D4}",
    "abc \u{5D0}\u{5D1}\u{5D2} def",
    "\u{5D0}\u{5D1}\u{5D2} abc \u{5D3}\u{5D4}",
    "\u{5D0}\u{5D1} 123 \u{5D2}\u{5D3} x",
    "abc \u{5D0}\u{5D1}\u{5D2}",
    "abc \u{5D0}\u{5D1}\n\u{5D2}\u{5D3} def\n\n\u{5D4}\u{5D5} 1 k\nxyz \u{5D6}",
    "e\u{301} \u{1F1FA}\u{1F1F8} \u{5D0}\u{5B8}\u{5D1} fi",
    "one \u{5D0}\u{5D1}\u{5D2} two \u{5D3}\u{5D4}\u{5D5} three \u{5D6}\u{5D7}\u{5D8} four",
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

    fn reading(&self, at: TextPosition) -> TextDirection {
        match self {
            Self::Line(painter) => painter.reading_direction(at),
            Self::Lines(painter) => painter.reading_direction(at),
        }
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
/// Red-check: put a caret past a line's end at the text the next line starts with, wherever that is
/// painted.
/// ```diff
/// src/text_painter/side_step.rs
/// -(left && edge.offset != entry).then_some(edge)
/// +(left && false).then_some(edge)
/// ```
#[test]
fn a_caret_goes_to_its_side_over_text_of_either_direction() {
    for text in TEXTS {
        for direction in [Ltr, Rtl] {
            for width in [f64::INFINITY, 90.0] {
                for laid in Laid::both(text, direction, width) {
                    let what = format!("{text:?} {direction:?} in {width}");
                    let (back, on) = sides(direction);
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
                    let again = walk(&laid, end, back, character);
                    for place in &again {
                        assert!(
                            there.iter().any(|on| laid.at(*on) == laid.at(*place)),
                            "{what}: {place:?} is passed one way only"
                        );
                    }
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
/// -if is_last && direction == base {
/// +if direction == base {
/// ```
#[test]
fn a_word_step_ends_where_the_text_turns() {
    for text in TEXTS {
        for direction in [Ltr, Rtl] {
            for laid in Laid::both(text, direction, f64::INFINITY) {
                let what = format!("{text:?} {direction:?}");
                let (back, on) = sides(direction);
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
            TextPosition::downstream(14),
        ]
    );
}

/// Text that reads one way goes on that way in an application of the other direction: past the
/// right end of an English line comes the next one, and past its left end the one before.
///
/// Red-check: cross lines by the direction of the application.
/// ```diff
/// src/text_painter/side_step.rs
/// -let base = self.reading(line).unwrap_or_else(|| self.direction());
/// +let base = self.direction();
/// ```
/// Red-check: paint the caret before a break at the break, on the application's side.
/// ```diff
/// src/parley_text/caret.rs
/// -if before.0 == line && lines[line].clusters[at].hard_break =>
/// +if false && before.0 == line && lines[line].clusters[at].hard_break =>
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
                let next = laid.step(TextPosition::downstream(end_of_first), on, character);
                assert_eq!(next, TextPosition::downstream(end_of_first + 1), "{what}");
                let before = laid.step(next, back, character);
                assert_eq!(before, TextPosition::downstream(end_of_first), "{what}");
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
