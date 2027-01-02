//! A word without a soft hyphen is parted by the rules of its language where a text asks for it
//! (ADR-0631 §3), and its text, carets and letters stay the ones they are.
//!
//! What such a line shows is compared with the same text that has the hyphens and hard breaks written
//! in it where the lines end.

use flui_foundation::geometry::{Offset, Size};
use flui_painting::typography::{
    Hyphens, InlineSpan, PlaceholderAlignment, PlaceholderDimensions, PlaceholderSpan, TextAlign,
    TextIndent, TextLanguage, TextOverflow, TextPosition, TextSpan, TextStyle, WordBreak,
};
use flui_painting::{
    Invalidation, TextConstraints, TextContext, TextMeasurement, TextPainter, TextSizing,
};

use super::soft_hyphen::{inked, width_of};
use super::text_rewrap::{everything, fonts, keeping_nothing, painter};

fn language(tag: &str) -> TextLanguage {
    tag.parse().expect("a tag")
}

fn hyphenated(text: impl Into<InlineSpan>, tag: &str) -> TextPainter {
    painter(text)
        .with_hyphens(Hyphens::Auto)
        .with_language(language(tag))
}

/// `text` as `painter` breaks it, with a hyphen and a hard break written where a line ends inside a
/// word, and a hard break where it ends after one.
fn written(painter: &TextPainter, text: &str) -> String {
    let lines = painter.line_metrics();
    let mut written = String::new();
    for line in &lines {
        let end = line.end_index;
        let line = &text[line.start_index..end];
        written.push_str(line.trim_end());
        if line.ends_with(char::is_alphabetic) && text[end..].starts_with(char::is_alphabetic) {
            written.push('\u{2010}');
        }
        // A hard break stays the one it is: that of two characters is a space wider here.
        let rest = &text[end..];
        let hard = ["\r\n", "\u{2028}"]
            .into_iter()
            .find(|hard| rest.starts_with(hard));
        written.push_str(hard.unwrap_or("\n"));
    }
    let whole = written.trim_end().len();
    written.truncate(whole);
    written
}

/// How many lines of `painter` end inside a word of `text`.
fn parted(painter: &TextPainter, text: &str) -> usize {
    written(painter, text).matches("\u{2010}\n").count()
}

const PROSE: &str = "Internationalisation of considerable complexity\r\nnecessitates \
    extraordinary\u{2028}typographical consideration, notwithstanding contemporary \
    development";

/// At every width a line shows what the same line with its hyphen written does, wherever it is aligned,
/// and stands in its box.
///
/// Red-check: draw no hyphen past a letter.
/// ```diff
/// src/parley_text/shape/shown.rs
/// -                last.hyphen = Some(ShownHyphen::Past {
/// +                let _ = Some(ShownHyphen::Past {
/// ```
#[test]
fn a_parted_word_shows_the_hyphen_it_would_have_written() {
    let mut ctx = TextContext::new(&fonts());
    let mut most = 0;
    for align in [TextAlign::Start, TextAlign::Center, TextAlign::End] {
        for width in (90..260).step_by(17).map(f64::from) {
            let mut parted_text = hyphenated(TextSpan::new(PROSE), "en").with_text_align(align);
            parted_text
                .layout(&mut ctx, width, width)
                .expect("lays out");
            assert!(parted_text.width() <= width, "nothing leaves {width}");
            let text = written(&parted_text, PROSE);
            most = most.max(parted(&parted_text, PROSE));
            let mut by_hand = painter(TextSpan::new(text.as_str())).with_text_align(align);
            by_hand.layout(&mut ctx, width, width).expect("lays out");
            let (shown, expected) = (inked(&parted_text), inked(&by_hand));
            assert_eq!(shown.len(), expected.len(), "{text:?} at {width}");
            for (shown, expected) in shown.iter().zip(&expected) {
                assert_eq!(
                    (shown.0, shown.1),
                    (expected.0, expected.1),
                    "{text:?} at {width}"
                );
                // Summed in another order, the last bits of a place are others.
                assert!(
                    (shown.2 - expected.2).abs() < 0.01,
                    "{shown:?}, not {expected:?}"
                );
            }
            let widths = |painter: &TextPainter| {
                let lines = painter.line_metrics();
                lines.iter().map(|line| line.width).collect::<Vec<_>>()
            };
            for (shown, expected) in widths(&parted_text).iter().zip(widths(&by_hand)) {
                assert!(
                    (shown - expected).abs() < 0.01,
                    "{shown}, not {expected}: {align:?} {text:?} at {width}"
                );
            }
        }
    }
    assert!(most >= 3, "{most} words are parted at most");
}

/// A word is parted where its language says, that of its span before that of the paragraph, and stays
/// whole in a language without rules and in none.
///
/// Red-check: part each word by the language of the paragraph.
/// ```diff
/// src/parley_text/breaks/hyphenation.rs
/// -                (text.len(), language.or(default))
/// +                (text.len(), default)
/// ```
#[test]
fn a_word_is_parted_by_its_language() {
    let mut ctx = TextContext::new(&fonts());
    let word = "Silbentrennung";
    let ends = |painter: &mut TextPainter, ctx: &mut TextContext| {
        let narrowest = painter.min_intrinsic_width(ctx).expect("measures");
        painter.layout(ctx, 0.0, narrowest).expect("lays out");
        let lines = painter.line_metrics();
        lines
            .iter()
            .map(|line| word[line.start_index..line.end_index].to_owned())
            .collect::<Vec<_>>()
    };
    let german = ends(&mut hyphenated(TextSpan::new(word), "de-AT"), &mut ctx);
    assert_eq!(german, ["Sil", "ben", "tren", "nung"]);
    let of_text = TextSpan::styled(word, TextStyle::new().with_language(language("de")));
    let of_span = TextSpan::new("").with_child(of_text.clone());
    assert_eq!(ends(&mut hyphenated(of_text, "ja"), &mut ctx), german);
    assert_eq!(ends(&mut hyphenated(of_span, "ja"), &mut ctx), german);
    // Its two spans are of one language, and so it is one word.
    let of_two = TextSpan::new("Silben")
        .with_child(TextSpan::new("trennung").with_style(TextStyle::new().with_font_size(14.0)));
    assert_eq!(ends(&mut hyphenated(of_two, "de"), &mut ctx), german);
    let whole = [word];
    assert_eq!(
        ends(&mut hyphenated(TextSpan::new(word), "ja"), &mut ctx),
        whole
    );
    let mut of_none = painter(TextSpan::new(word)).with_hyphens(Hyphens::Auto);
    assert_eq!(ends(&mut of_none, &mut ctx), whole);
    // Norwegian has two written forms and one set of rules.
    for tag in ["nb", "nn", "no"] {
        let norwegian = hyphenated(TextSpan::new("orddelingsregler"), tag);
        let narrowest = norwegian.min_intrinsic_width(&mut ctx).expect("measures");
        assert!(narrowest < width_of("orddelingsregler", &mut ctx), "{tag}");
    }
}

/// The line is broken before a part whose hyphen the box has no room for.
#[test]
fn a_part_whose_hyphen_does_not_fit_goes_to_the_next_line() {
    let mut ctx = TextContext::new(&fonts());
    let text = "an international";
    let with_hyphen = width_of("an inter\u{2010}", &mut ctx);
    let first_line = |width: f64, ctx: &mut TextContext| {
        let mut painter = hyphenated(TextSpan::new(text), "en");
        painter.layout(ctx, 0.0, width).expect("lays out");
        painter.line_metrics()[0].end_index
    };
    assert_eq!(first_line(with_hyphen + 0.01, &mut ctx), "an inter".len());
    assert_eq!(first_line(with_hyphen - 0.5, &mut ctx), "an in".len());
}

/// A paragraph taken from box to box, by one context and one painter, is what a fresh one is.
///
/// Red-check: take a line with a hyphen for one the sums tell.
/// ```diff
/// src/parley_text/line_ends.rs
/// -                of.breaks.parts_a_word_at(bytes) || of.text[..bytes].ends_with(SOFT_HYPHEN);
/// +                of.text[..bytes].ends_with(SOFT_HYPHEN);
/// ```
#[test]
fn a_dragged_text_is_parted_as_a_fresh_one() {
    let fonts = fonts();
    let mut ctx = TextContext::new(&fonts);
    let set = |align, overflow| {
        hyphenated(TextSpan::new(PROSE), "en")
            .with_text_align(align)
            .with_overflow(overflow)
            .with_indent(TextIndent::EachParagraph(1.0))
    };
    for (align, overflow, max_lines) in [
        (TextAlign::Start, TextOverflow::Visible, None),
        (TextAlign::Justify, TextOverflow::Visible, None),
        (TextAlign::End, TextOverflow::Ellipsis, Some(3)),
    ] {
        let set = || set(align, overflow).with_max_lines(max_lines);
        let mut dragged = set();
        for step in 0..40_u32 {
            // Down in small steps, and up in large ones.
            let width = 260.0 - f64::from((step * 7) % 173);
            dragged.layout(&mut ctx, 0.0, width).expect("lays out");
            let mut alone = keeping_nothing(&fonts);
            let mut fresh = set();
            fresh.layout(&mut alone, 0.0, width).expect("lays out");
            assert_eq!(
                everything(&dragged, &mut ctx, PROSE.len()),
                everything(&fresh, &mut alone, PROSE.len()),
                "{align:?} {overflow:?} at {width}"
            );
        }
    }
}

/// A point on the letter before a hyphen is told by the letter alone, and one on the hyphen is past the
/// letter. The caret before the break stands past the hyphen, as past a written one.
///
/// Red-check: take the hyphen for a part of the letter.
/// ```diff
/// src/parley_text/caret.rs
/// -        let left_half = x <= f32::midpoint(cluster.left, cluster.right - cluster.hyphen);
/// +        let left_half = x <= f32::midpoint(cluster.left, cluster.right);
/// ```
#[test]
fn a_point_on_the_hyphen_is_past_the_letter_before_it() {
    let mut ctx = TextContext::new(&fonts());
    let mut parted = hyphenated(TextSpan::new("international"), "en");
    let line = width_of("inter\u{2010}", &mut ctx);
    parted.layout(&mut ctx, 0.0, line + 0.01).expect("lays out");
    let (before_letter, after_letter) = (width_of("inte", &mut ctx), width_of("inter", &mut ctx));
    let at = |x: f64| parted.position_for_offset(Offset::new(x, 5.0));
    let end = TextPosition::upstream("inter".len());
    let letter = after_letter - before_letter;
    assert_eq!(at(before_letter + letter * 0.25).offset, "inte".len());
    assert_eq!(at(before_letter + letter * 0.75), end);
    assert_eq!(at(f64::midpoint(after_letter, line)), end);
    let caret = parted.offset_for_caret(end).dx;
    assert!((caret - line).abs() < 0.01, "{caret}, not {line}");
}

/// The places are counted past what stands beside a box, which breaks as before.
///
/// Red-check: forget the boxes where a word may be parted.
/// ```diff
/// src/parley_text/shape/shaper.rs
/// -            break_hints.answer().or_else(|| beside_a_box(pair))
/// +            break_hints.answer().or_else(|| beside_a_box(pair).and(None))
/// ```
#[test]
fn a_word_is_parted_beside_a_box() {
    let mut ctx = TextContext::new(&fonts());
    let set = |hyphens| {
        let text = TextSpan::new("international (")
            .with_child(PlaceholderSpan::measured(PlaceholderAlignment::Baseline))
            .with_child(TextSpan::new(") international"));
        hyphenated(text, "en").with_hyphens(hyphens)
    };
    let mut ends = |hyphens| {
        let mut painter = set(hyphens);
        TextMeasurement::new(&mut ctx, &TextSizing::fixed())
            .placeholders(&[PlaceholderDimensions::new(Size::new(20.0, 10.0))])
            .layout(&mut painter, TextConstraints::of_width(0.0, 60.0))
            .expect("lays out");
        let lines = painter.line_metrics();
        lines.iter().map(|line| line.end_index).collect::<Vec<_>>()
    };
    let parted = ends(Hyphens::Auto);
    let object = "international (".len();
    assert!(parted.contains(&"interna".len()), "{parted:?}");
    assert!(
        parted.contains(&(object + "\u{fffc}) interna".len())),
        "{parted:?}"
    );
    // UAX #14 ends no line between the brackets and what they are around.
    for beside in [object, object + "\u{fffc}".len()] {
        assert!(!parted.contains(&beside), "{parted:?}");
    }
}

/// Text at a weight its face lacks is shaped twice, and parted all the same; its hyphen is as bold.
#[test]
fn a_word_made_bolder_is_parted() {
    use flui_painting::typography::FontWeight;
    let mut ctx = TextContext::new(&fonts());
    let bold = || TextStyle::new().with_font_weight(FontWeight::W900);
    let mut parted = hyphenated(TextSpan::styled("international", bold()), "en");
    parted.layout(&mut ctx, 0.0, 60.0).expect("lays out");
    let mut by_hand = painter(TextSpan::styled("interna\u{2010}\ntional", bold()));
    by_hand.layout(&mut ctx, 0.0, 60.0).expect("lays out");
    let glyphs = |painter: &TextPainter| {
        let inked = inked(painter);
        inked.iter().map(|glyph| glyph.1).collect::<Vec<_>>()
    };
    assert_eq!(glyphs(&parted), glyphs(&by_hand));
}

#[test]
fn a_text_is_kept_apart_from_the_same_one_that_is_not_parted() {
    let mut ctx = TextContext::new(&fonts());
    let mut changed = hyphenated(TextSpan::new("international"), "en");
    for (hyphens, shows_one) in [
        (Hyphens::Manual, false),
        (Hyphens::Auto, true),
        (Hyphens::Hidden, false),
        (Hyphens::Auto, true),
    ] {
        assert_eq!(changed.set_hyphens(hyphens), Invalidation::Layout);
        assert_eq!(changed.set_hyphens(hyphens), Invalidation::None);
        let width = width_of("inter\u{2010}", &mut ctx) + 0.01;
        changed.layout(&mut ctx, 0.0, width).expect("lays out");
        let shown = inked(&changed).len();
        assert_eq!(
            shown > "international".len(),
            shows_one,
            "{hyphens:?}: {shown}"
        );
    }
}

/// A word beside another script is parted as it is alone, with no hyphen between the two, where a line
/// ends without one; and what comes after is parted and kept as asked.
#[test]
fn a_word_beside_another_script_is_parted_alone() {
    let mut ctx = TextContext::new(&fonts());
    let text = "한국company international 대한민국의 中国phone";
    let mut set = hyphenated(TextSpan::new(text), "en").with_word_break(WordBreak::KeepHangul);
    let narrowest = set.min_intrinsic_width(&mut ctx).expect("measures");
    let mut ends = Vec::new();
    for step in 0..60 {
        let width = narrowest + f64::from(step) * 5.0;
        set.layout(&mut ctx, 0.0, width).expect("lays out");
        ends.extend(set.line_metrics().iter().map(|line| line.end_index));
        let mut alone = keeping_nothing(&fonts());
        let mut fresh = hyphenated(TextSpan::new(text), "en");
        fresh.set_word_break(WordBreak::KeepHangul);
        fresh.layout(&mut alone, 0.0, width).expect("lays out");
        let lines = |painter: &TextPainter| format!("{:?}", painter.line_metrics());
        assert_eq!(lines(&set), lines(&fresh), "{width}");
    }
    let at = str::len;
    assert!(ends.contains(&at("한국company interna")), "{ends:?}");
    let korean = at("한국company international ");
    assert!(ends.contains(&korean), "{ends:?}");
    let inside = korean + 1..korean + "대한민국의".len();
    assert!(!ends.iter().any(|end| inside.contains(end)), "{ends:?}");

    // Between the ideograph and the word the line ends as it did, and shows nothing.
    let mut beside = hyphenated(TextSpan::new("中国phone"), "en");
    let width = width_of("phone", &mut ctx) + 0.01;
    beside.layout(&mut ctx, 0.0, width).expect("lays out");
    assert_eq!(beside.line_metrics()[0].end_index, "中国".len());
    assert_eq!(inked(&beside).len(), "中国phone".chars().count());
}

/// A wide letter is of the script of the word past it, and a line ends between the two by rule. The place
/// is told once, so those after it are told too.
///
/// Red-check: tell of the place twice.
/// ```diff
/// src/parley_text/breaks.rs
/// -                told.peek() != Some(&byte)
/// +                told.peek() != Some(&byte) || true
/// ```
#[test]
fn a_place_a_line_may_end_at_already_is_told_once() {
    let mut ctx = TextContext::new(&fonts());
    let text = "ＳＫcompany international 中文字中文字";
    let last = "ＳＫcompany international ".len();
    let set = || hyphenated(TextSpan::new(text), "en").with_word_break(WordBreak::KeepAll);
    let mut dragged = set();
    let whole = dragged.max_intrinsic_width(&mut ctx).expect("measures");
    let mut ends = Vec::new();
    for step in 0..30 {
        let width = whole - f64::from(step) * whole / 40.0;
        dragged.layout(&mut ctx, 0.0, width).expect("lays out");
        ends.extend(dragged.line_metrics().iter().map(|line| line.end_index));
        let mut fresh = set();
        fresh
            .layout(&mut keeping_nothing(&fonts()), 0.0, width)
            .expect("lays out");
        let lines = |painter: &TextPainter| format!("{:?}", painter.line_metrics());
        assert_eq!(lines(&dragged), lines(&fresh), "{width}");
    }
    assert!(ends.contains(&"ＳＫcompany interna".len()), "{ends:?}");
    assert!(
        !ends.iter().any(|end| (last + 1..text.len()).contains(end)),
        "{ends:?}"
    );
}

/// The scripts of India part a word and show nothing there.
#[test]
fn a_word_of_an_indian_script_is_parted_without_a_hyphen() {
    let mut ctx = TextContext::new(&fonts());
    let word = "தமிழ்நாடு";
    let first = hyphenated(TextSpan::new("தமிழ்"), "ta");
    let width = first.max_intrinsic_width(&mut ctx).expect("measures") + 0.01;
    let mut parted = hyphenated(TextSpan::new(word), "ta");
    parted.layout(&mut ctx, 0.0, width).expect("lays out");
    assert_eq!(parted.line_metrics()[0].end_index, "தமிழ்".len());

    let mut by_hand = hyphenated(TextSpan::new("தமிழ்\nநாடு"), "ta");
    by_hand.layout(&mut ctx, 0.0, width).expect("lays out");
    assert_eq!(inked(&parted), inked(&by_hand));
}
