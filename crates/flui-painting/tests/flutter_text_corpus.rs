//! Where Flutter breaks and places the lines of a text, in numbers taken from a real Flutter: each
//! case of `fixtures/flutter-3.50.4/texts.json` is a text in the bundled Roboto at a width, and
//! `text_lines.json` holds how Flutter 3.50.4 lays it out. The generator beside them wrote it.
//!
//! What this crate answers in another way on purpose is left out:
//!
//! - the heights, a line without a height of its own being set by another rule;
//! - a caret inside a grapheme, which has a place of its own here, and one in the text past the last
//!   kept line, which is after the spaces that line ends with;
//! - how far a caret after spaces that hang past the box lies outside it: Flutter cuts it at the edge,
//!   and here the editable text does.

use flui_foundation::TextDirection;
use flui_foundation::geometry::Offset;
use flui_painting::text_boundaries::is_grapheme_boundary;
use flui_painting::typography::{
    LineMetrics, TextAffinity, TextAlign, TextPosition, TextSpan, TextStyle,
};
use flui_painting::{FontCollection, TextContext, TextPainter};
use serde_json::Value;

const TEXTS: &str = include_str!("fixtures/flutter-3.50.4/texts.json");
const LINES: &str = include_str!("fixtures/flutter-3.50.4/text_lines.json");

/// How far a number may lie from Flutter's: Flutter places in `f32`, and adds the advances of a
/// line in another order.
const TOLERANCE: f64 = 0.01;

fn cases(file: &str) -> Vec<Value> {
    let file: Value = serde_json::from_str(file).expect("the corpus is JSON");
    assert_eq!(file["flutter"], "3.50.4");
    file["cases"].as_array().expect("cases").clone()
}

fn number(value: &Value) -> f64 {
    value
        .as_f64()
        .unwrap_or_else(|| panic!("a number, not {value}"))
}

fn index(value: &Value) -> usize {
    let index = value
        .as_u64()
        .unwrap_or_else(|| panic!("an index, not {value}"));
    usize::try_from(index).expect("an index of a text")
}

fn rows(value: &Value) -> &[Value] {
    value
        .as_array()
        .unwrap_or_else(|| panic!("a list, not {value}"))
}

fn near(ours: f64, theirs: f64) -> bool {
    (ours - theirs).abs() <= TOLERANCE
}

fn align(name: &str) -> TextAlign {
    match name {
        "left" => TextAlign::Left,
        "right" => TextAlign::Right,
        "center" => TextAlign::Center,
        "justify" => TextAlign::Justify,
        "start" => TextAlign::Start,
        "end" => TextAlign::End,
        other => panic!("no alignment {other}"),
    }
}

/// The byte each UTF-16 offset of `text` lies at, Flutter's offsets counting UTF-16 units.
fn bytes_of(text: &str) -> Vec<usize> {
    text.char_indices()
        .flat_map(|(at, character)| std::iter::repeat_n(at, character.len_utf16()))
        .chain([text.len()])
        .collect()
}

/// The line `y` lies in.
fn line_at(lines: &[LineMetrics], y: f64) -> usize {
    lines
        .iter()
        .position(|line| y < line.baseline)
        .unwrap_or(lines.len() - 1)
}

/// What `case` is laid out as that Flutter lays out otherwise.
fn differences(case: &Value, theirs: &Value, context: &mut TextContext) -> Vec<String> {
    let text = case["text"].as_str().expect("a text");
    let width = number(&case["width"]);
    let style = TextStyle::new()
        .with_font_family("Roboto")
        .with_font_size(number(&case["size"]));
    let mut painter = TextPainter::new()
        .with_text(TextSpan::new(text.to_owned()).with_style(style))
        .with_text_direction(TextDirection::Ltr)
        .with_text_align(align(case["align"].as_str().expect("an alignment")))
        .with_max_lines(
            case["maxLines"]
                .as_u64()
                .map(|lines| u32::try_from(lines).expect("a few lines")),
        );
    painter
        .layout(context, width, width)
        .expect("the text lays out");

    let mut found = Vec::new();
    let mut hold = |holds: bool, what: String| {
        if !holds {
            found.push(what);
        }
    };
    let widest = painter
        .max_intrinsic_width(context)
        .expect("the text is measured");
    hold(
        near(widest, number(&theirs["widest"])),
        format!("on one line {widest}, not {}", theirs["widest"]),
    );
    hold(
        theirs["cut"] == painter.did_exceed_max_lines(),
        format!("cut is not {}", theirs["cut"]),
    );
    let lines = painter.line_metrics();
    let their_lines = rows(&theirs["lines"]);
    hold(
        lines.len() == their_lines.len(),
        format!("{} lines, not {}", lines.len(), their_lines.len()),
    );
    for (at, (ours, theirs)) in lines.iter().zip(their_lines).enumerate() {
        hold(
            near(ours.left, number(&theirs[0]))
                && near(ours.width, number(&theirs[1]))
                && theirs[2] == ours.hard_break,
            format!(
                "line {at} is {:?}, not {theirs}",
                (ours.left, ours.width, ours.hard_break)
            ),
        );
    }
    let bytes = bytes_of(text);
    let shown = lines.last().expect("a line").end_excluding_whitespace;
    for (offset, theirs) in rows(&theirs["carets"]).iter().enumerate() {
        if bytes[offset] > shown || !is_grapheme_boundary(text, bytes[offset]) {
            continue;
        }
        let ours =
            painter.offset_for_caret(TextPosition::new(bytes[offset], TextAffinity::Downstream));
        let line = line_at(&lines, ours.dy);
        hold(
            line == index(&theirs[0]) && near(ours.dx.clamp(0.0, width), number(&theirs[1])),
            format!(
                "the caret at {offset} is {:?}, not {theirs}",
                (line, ours.dx)
            ),
        );
    }
    for theirs in rows(&theirs["points"]) {
        let (Some(line), x) = (lines.get(index(&theirs[0])), number(&theirs[1])) else {
            continue;
        };
        let ours = painter
            .position_for_offset(Offset::new(x, line.baseline - 3.0))
            .offset;
        hold(
            ours == bytes[index(&theirs[2])],
            format!("the point {theirs} is at byte {ours}"),
        );
    }
    found
}

pub(crate) fn every_text_of_the_corpus_breaks_and_stands_as_in_flutter() {
    let (texts, answers) = (cases(TEXTS), cases(LINES));
    assert_eq!(texts.len(), answers.len(), "an answer for each case");
    let mut context = TextContext::new(&FontCollection::new());
    let mut failed = Vec::new();
    for (case, theirs) in texts.iter().zip(&answers) {
        assert_eq!(case["name"], theirs["name"], "the answers follow the cases");
        for difference in differences(case, theirs, &mut context) {
            failed.push(format!("{}: {difference}", case["name"]));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}
