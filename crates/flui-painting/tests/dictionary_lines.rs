//! The lines of a script written without spaces end between the words its dictionary tells
//! (ADR-0627).

use flui_foundation::TextDirection;
use flui_painting::testing::text_context_rebreaks;
use flui_painting::text_boundaries::word_segments;
use flui_painting::typography::TextSpan;
use flui_painting::{FontCollection, TextContext, TextPainter};

/// How often Parley found the lines of `text`, a text of Thai, laid out at 61 widths from that of its
/// widest word to that of the whole of it, where each line ends with a word and as a fresh layout has it.
fn rebreaks_of(text: &str) -> u64 {
    let painter = || {
        TextPainter::new()
            .with_text(TextSpan::new(text))
            .with_text_direction(TextDirection::Ltr)
    };
    let words: Vec<usize> = word_segments(text).map(|word| word.end).collect();
    let mut ctx = TextContext::new(&FontCollection::new());
    let mut paragraph = painter();
    let widest_word = paragraph.min_intrinsic_width(&mut ctx).expect("measures");
    let whole = paragraph.max_intrinsic_width(&mut ctx).expect("measures");
    assert!(
        widest_word < whole / 4.0,
        "a word of {text} is as wide as {widest_word} of {whole}"
    );
    let mut most_lines = 0;
    // The first width that moves the lines is Parley's to break.
    for width in [whole, widest_word] {
        paragraph.layout(&mut ctx, width, width).expect("lays out");
    }
    let before = text_context_rebreaks(&ctx);
    for step in 0..=60 {
        let width = widest_word + (whole - widest_word) * f64::from(step) / 60.0;
        paragraph.layout(&mut ctx, width, width).expect("lays out");
        let lines = paragraph.line_metrics();
        most_lines = most_lines.max(lines.len());
        for line in &lines {
            assert!(
                words.contains(&line.end_index),
                "at {width} a line of {text} ends inside a word, at {} of {words:?}",
                line.end_index
            );
        }
        let mut fresh = painter();
        let mut alone = TextContext::new(ctx.fonts());
        fresh.layout(&mut alone, width, width).expect("lays out");
        assert_eq!(
            format!("{lines:?}"),
            format!("{:?}", fresh.line_metrics()),
            "{text} at {width}"
        );
    }
    assert!(most_lines > 4, "{text} has at most {most_lines} lines");
    text_context_rebreaks(&ctx) - before
}

/// At every width no narrower than its widest word, a line of Thai ends where a word does.
///
/// Fails if Parley is not given the dictionary: a line then ends where its width does.
#[test]
fn a_line_of_thai_ends_where_a_word_does() {
    rebreaks_of("ยินดีต้อนรับสู่ประเทศไทยที่มีอาหารอร่อย ภาษาไทยไม่มีช่องว่างระหว่างคำ");
}

/// The lines of Thai are added up from its shaping, as those of any text are, and end where Parley
/// ends them. The text has no mark: the bundled face has no Thai, and gives a mark a width of its own.
///
/// Fails if no table is made of such a text, or one with other words than Parley's.
#[test]
fn the_lines_of_thai_are_added_up() {
    let rebreaks = rebreaks_of(&"ภาษาไทยราคาตลาดอาหารชาวนา".repeat(3));
    assert!(rebreaks <= 1, "Parley broke the lines {rebreaks} times");
}
