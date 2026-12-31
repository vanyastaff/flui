//! A line of Korean ends between words where a text asks for it (ADR-0631 §2).

use flui_foundation::TextDirection;
use flui_foundation::geometry::Size;
use flui_painting::typography::{
    PlaceholderAlignment, PlaceholderDimensions, PlaceholderSpan, TextSpan, WordBreak,
};
use flui_painting::{
    FontCollection, Invalidation, TextConstraints, TextContext, TextMeasurement, TextPainter,
    TextSizing,
};

const KOREAN: &str = "대한민국의 국어는 한국어이다. 2026년에 K팝(대중음악)을 듣는 親한국파";
const CHINESE: &str = "文字處理的基本單位是字";
const JAPANESE: &str = "今日はとても良い天気です";

fn painter(text: &str, word_break: WordBreak) -> TextPainter {
    TextPainter::new()
        .with_text(TextSpan::new(text))
        .with_text_direction(TextDirection::Ltr)
        .with_word_break(word_break)
}

/// Every place a line of `text` ends at, over many widths from that of its widest word up.
fn ends(text: &str, word_break: WordBreak) -> Vec<usize> {
    let mut ctx = TextContext::new(&FontCollection::new());
    let mut set = painter(text, word_break);
    let narrowest = set.min_intrinsic_width(&mut ctx).expect("measures");
    let whole = set.max_intrinsic_width(&mut ctx).expect("measures");
    let mut ends = Vec::new();
    for step in 0..=40 {
        let width = narrowest + (whole - narrowest) * f64::from(step) / 40.0;
        set.layout(&mut ctx, 0.0, width).expect("lays out");
        let lines = set.line_metrics();
        ends.extend(lines.iter().map(|line| line.end_index));
        let mut fresh = painter(text, word_break);
        let mut alone = TextContext::new(ctx.fonts());
        fresh.layout(&mut alone, 0.0, width).expect("lays out");
        assert_eq!(
            format!("{lines:?}"),
            format!("{:?}", fresh.line_metrics()),
            "{text} at {width}"
        );
    }
    ends.sort_unstable();
    ends.dedup();
    ends
}

/// The bytes just past each space of `text`, and its end.
fn past_spaces(text: &str) -> Vec<usize> {
    let spaces = text.match_indices(' ').map(|(at, _)| at + 1);
    spaces.chain([text.len()]).collect()
}

/// Red-check: tell Parley of no place.
/// ```diff
/// src/parley_text/breaks.rs
/// -                    places.push((pairs, place.kind == Kind::Hyphen));
/// +                    let _ = (pairs, place.kind == Kind::Hyphen);
/// ```
#[test]
fn a_line_of_korean_ends_between_words() {
    for word_break in [WordBreak::KeepHangul, WordBreak::KeepAll] {
        let ends = ends(KOREAN, word_break);
        let words = past_spaces(KOREAN);
        assert!(
            ends.iter().all(|end| words.contains(end)),
            "{word_break:?}: {ends:?}, not among {words:?}"
        );
        assert!(ends.len() > 4, "{word_break:?}: {ends:?}");
    }
    let syllables = ends(KOREAN, WordBreak::Normal);
    assert!(syllables.len() > past_spaces(KOREAN).len(), "{syllables:?}");
}

/// Chinese and Japanese have no spaces to break at, and break as they did beside Korean that does not.
///
/// Red-check: keep the words of every script.
/// ```diff
/// src/parley_text/breaks.rs
/// -                && (word_break == WordBreak::KeepAll || beside_hangul());
/// +                && (word_break == WordBreak::KeepAll || true);
/// ```
#[test]
fn chinese_and_japanese_break_between_ideographs_where_hangul_is_kept() {
    for text in [CHINESE, JAPANESE] {
        let kept = ends(text, WordBreak::KeepHangul);
        assert_eq!(kept, ends(text, WordBreak::Normal), "{text}");
        assert!(kept.len() > 4, "{text}: {kept:?}");
        assert_eq!(ends(text, WordBreak::KeepAll), [text.len()], "{text}");
    }
    let beside_korean = format!("한국어 {CHINESE}");
    let kept = ends(&beside_korean, WordBreak::KeepHangul);
    let word = "한국어 ".len();
    assert!(kept.iter().all(|&end| end >= word), "{kept:?}");
    assert!(kept.len() > 4, "{kept:?}");
}

/// The places are counted past every kind of hard break, and past a box.
#[test]
fn korean_is_kept_past_hard_breaks_and_a_box() {
    let mut ctx = TextContext::new(&FontCollection::new());
    let before = "가나\r\n다라\u{2028}마바\u{b}\u{85}사아 자차카 ";
    let text = TextSpan::new(before)
        .with_child(PlaceholderSpan::measured(PlaceholderAlignment::Baseline))
        .with_child(TextSpan::new(" 타파하\n\n가나다 라마바"));
    let mut set = TextPainter::new()
        .with_text(text)
        .with_text_direction(TextDirection::Ltr)
        .with_word_break(WordBreak::KeepHangul);
    let width = {
        let word = painter("자차카", WordBreak::Normal);
        word.max_intrinsic_width(&mut ctx).expect("measures")
    };
    TextMeasurement::new(&mut ctx, &TextSizing::fixed())
        .placeholders(&[PlaceholderDimensions::new(Size::new(10.0, 10.0))])
        .layout(&mut set, TextConstraints::of_width(0.0, width + 1.0))
        .expect("lays out");
    let whole = format!("{before}\u{fffc} 타파하\n\n가나다 라마바");
    let lines = set.line_metrics();
    let lines: Vec<_> = (lines.iter())
        .map(|line| whole[line.start_index..line.end_index].trim())
        .collect();
    for word in ["사아", "자차카", "타파하", "가나다", "라마바"] {
        assert!(
            lines.iter().any(|line| line.contains(word)),
            "{word} is parted in {lines:?}"
        );
    }
    assert!(lines.len() >= 9, "{lines:?}");
}

/// Red-check: find the text laid out before, wherever it may break.
/// ```diff
/// src/parley_text/shape_cache.rs
/// -            && *word_break == spec.word_break
/// +            && (*word_break == spec.word_break || true)
/// -        spec.word_break.hash(&mut hasher);
/// +
/// ```
#[test]
fn a_text_is_kept_apart_from_the_same_one_that_breaks_elsewhere() {
    let mut ctx = TextContext::new(&FontCollection::new());
    let text = "대한민국의 국어";
    let mut changed = painter(text, WordBreak::Normal);
    let width = 1.0
        + painter("대한민국의", WordBreak::Normal)
            .max_intrinsic_width(&mut ctx)
            .expect("measures");
    let mut first_end = |set: &mut TextPainter| {
        set.layout(&mut ctx, 0.0, width * 0.7).expect("lays out");
        set.line_metrics()[0].end_index
    };
    let parted = first_end(&mut changed);
    assert!(parted < "대한민국의".len());
    assert_eq!(
        changed.set_word_break(WordBreak::KeepHangul),
        Invalidation::Layout
    );
    assert_eq!(
        changed.set_word_break(WordBreak::KeepHangul),
        Invalidation::None
    );
    let narrowest = changed.min_intrinsic_width(&mut TextContext::new(&FontCollection::new()));
    let of_syllables = painter(text, WordBreak::Normal)
        .min_intrinsic_width(&mut TextContext::new(&FontCollection::new()));
    assert!(narrowest.expect("measures") > of_syllables.expect("measures"));
    // A word wider than the box is cut to it.
    assert_eq!(first_end(&mut changed), parted);
}
