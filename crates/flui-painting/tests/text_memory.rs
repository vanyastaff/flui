//! What a laid-out text keeps on the heap: as much as it holds, whatever was laid out before it.

use flui_foundation::TextDirection;
use flui_foundation::geometry::Offset;
use flui_foundation::testing::heap::{CountingAllocator, HeapCounts};
use flui_painting::testing::{bound_shape_cache, drop_kept_texts, kept_text_bytes};
use flui_painting::typography::{
    FontWeight, PlaceholderAlignment, PlaceholderSpan, TextAlign, TextPosition, TextSpan, TextStyle,
};
use flui_painting::{
    Canvas, FontCollection, LongTextPainter, TextContext, TextMeasurement, TextPainter, TextSizing,
};

fn painter(text: &str) -> TextPainter {
    TextPainter::new()
        .with_text(TextSpan::new(text))
        .with_text_direction(TextDirection::Ltr)
}

/// What laying `text` out in a new painter on `context` asks of the heap and leaves on it.
fn laid_out(context: &mut TextContext, text: &str) -> HeapCounts {
    let mut painter = painter(text);
    let (heap, ()) = HeapCounts::during(|| {
        painter
            .layout(context, 0.0, 2000.0)
            .expect("the fixture lays out");
    });
    heap
}

/// [`laid_out`], asked how wide the text is before.
fn asked_and_laid_out(context: &mut TextContext, text: &str) -> HeapCounts {
    let mut painter = painter(text);
    let (heap, ()) = HeapCounts::during(|| {
        TextMeasurement::new(context, &TextSizing::fixed())
            .max_intrinsic_width(&painter)
            .expect("the fixture measures");
        painter
            .layout(context, 0.0, 2000.0)
            .expect("the fixture lays out");
    });
    heap
}

/// A context that has loaded its fonts and laid out a text longer than every one after it, and
/// keeps no text for a painter to come.
fn warm() -> TextContext {
    assert!(CountingAllocator::is_installed());
    let mut context = TextContext::new(&FontCollection::new());
    bound_shape_cache(&mut context, 0, 0, 0);
    for text in [
        "an earlier text",
        "a label longer than every one that comes after it here",
        &"many words of a long text ".repeat(20),
    ] {
        laid_out(&mut context, text);
    }
    context
}

/// A text on one line keeps its letters, a glyph and an advance each, beside what a paragraph of
/// any length does: two blocks, and eight bytes a letter. The text is the one its span holds; up to
/// `SharedText::IN_PLACE` bytes it lies in the paragraph, eight bytes more than a pointer to it and no
/// block of its own beside. One word of it is for the places a language or a script moves the breaks to
/// (ADR-0631).
#[test]
pub(crate) fn a_label_holds_what_its_line_shows() {
    let mut context = warm();
    let [short, long] = ["Delivered", "Delivered, and signed for at the door"].map(|text| {
        let heap = laid_out(&mut context, text);
        assert_eq!((heap.allocations, heap.reallocations), (2, 0), "{text:?}");
        heap.live_bytes
    });
    assert!(short <= 432, "{short}");
    assert!(long - short <= 28 * 9, "{long} and {short}");
}

/// A label keeps what Parley says of its characters, its one run and its one line, and none of
/// the room the buffers it was built in have: as much after a page of text as after a word.
#[test]
pub(crate) fn a_text_keeps_the_heap_it_fills() {
    let kept = |context: &mut TextContext, text: &str| laid_out(context, text).live_bytes;
    let mut context = warm();
    let mut cold = TextContext::new(&FontCollection::new());
    bound_shape_cache(&mut cold, 0, 0, 0);
    for text in [
        "an earlier text",
        "a label longer than every one that comes after it here",
    ] {
        laid_out(&mut cold, text);
    }
    for (text, most) in [
        ("ORD-10293", 1_700),
        ("Margaret Hamilton", 2_000),
        ("A line of forty characters, more or less", 3_000),
    ] {
        let bytes = kept(&mut context, text);
        assert!(bytes <= most, "{text:?} keeps {bytes} bytes");
        // Its first layout there grows the buffers it is built in.
        kept(&mut cold, text);
        assert_eq!(kept(&mut cold, text), bytes, "{text:?}");
    }
}

/// A text new to its painter is shaped in the buffers the context keeps: it asks the heap for
/// what it keeps and grows nothing.
#[test]
pub(crate) fn a_new_text_asks_for_what_it_keeps() {
    let mut context = warm();
    for text in [
        "Margaret Hamilton",
        "A line of forty characters, more or less",
    ] {
        let heap = laid_out(&mut context, text);
        assert_eq!(heap.reallocations, 0, "{text:?}: {heap:?}");
        assert!(
            heap.allocated_bytes <= heap.live_bytes + 128,
            "{text:?}: {heap:?}"
        );
    }
}

/// What a context keeps of a style, to shape the letters of its next label alone, is small: the styles of
/// one face share what the shaper reads of it.
#[test]
pub(crate) fn a_further_style_of_a_face_is_kept_in_little() {
    let mut context = warm();
    let mut learnt = |size| {
        let style = TextStyle::new().with_font_size(size);
        let lay_out = |context: &mut TextContext| {
            let mut painter = TextPainter::new()
                .with_text(TextSpan::styled("Delivered", style.clone()))
                .with_text_direction(TextDirection::Ltr);
            let (heap, ()) = HeapCounts::during(|| {
                painter
                    .layout(context, 0.0, 2000.0)
                    .expect("the fixture lays out");
            });
            heap.live_bytes
        };
        lay_out(&mut context);
        let second = lay_out(&mut context);
        second - lay_out(&mut context)
    };
    for size in [21.0, 22.0, 23.0] {
        let bytes = learnt(size);
        assert!(bytes > 0, "premise: the style is learnt");
        assert!(bytes <= 4_096, "{size}: {bytes}");
    }
}

/// A painter whose text changes keeps its buffers for the next one, whether that is asked how wide
/// it is first or laid out at once: it asks the heap for less than half of what a new painter does that
/// is asked first.
#[test]
pub(crate) fn a_changed_text_is_shaped_where_the_last_one_was() {
    let mut context = warm();
    let new = asked_and_laid_out(&mut context, "Total: 9").allocations;
    let mut painter = painter("Total: 9");
    let mut lay_out = |painter: &mut TextPainter, is_asked: bool| {
        if is_asked {
            TextMeasurement::new(&mut context, &TextSizing::fixed())
                .max_intrinsic_width(painter)
                .expect("the fixture measures");
        }
        painter
            .layout(&mut context, 0.0, 2000.0)
            .expect("the fixture lays out");
    };
    lay_out(&mut painter, false);
    // A label has no buffers, so the first text measured after it asks for them.
    painter.set_text(Some(TextSpan::new("Total: 10").into()));
    lay_out(&mut painter, true);
    let rows = (11..20).zip([false, true].into_iter().cycle());
    for (total, is_asked) in rows.chain((98..105).map(|total| (total, false))) {
        painter.set_text(Some(TextSpan::new(format!("Total: {total}")).into()));
        let (heap, ()) = HeapCounts::during(|| lay_out(&mut painter, is_asked));
        assert!(
            2 * heap.allocations < new,
            "{total}, asked first: {is_asked}: {heap:?}, a new one {new}"
        );
    }
}

/// A label whose text changes is a label again, which the context's own buffers shape: it asks the
/// heap for its letters, and the layout lets go of the text it showed before.
#[test]
pub(crate) fn a_changed_label_is_shaped_in_the_contexts_buffers() {
    let mut context = warm();
    let mut painter = painter("Total: 10");
    painter
        .layout(&mut context, 0.0, 2000.0)
        .expect("the fixture lays out");
    for total in 11..20 {
        painter.set_text(Some(TextSpan::new(format!("Total: {total}")).into()));
        let (heap, ()) = HeapCounts::during(|| {
            painter
                .layout(&mut context, 0.0, 2000.0)
                .expect("the fixture lays out");
        });
        assert!(
            heap.allocations <= 3 && heap.reallocations == 0 && heap.live_bytes.cast_signed() <= 0,
            "{total}: {heap:?}"
        );
    }
}

/// The buffers stay with the painter whatever it is asked between a change and the layout: of a text
/// that changes once more, asked under the sizing it is laid out in or another, or under a sizing
/// without its answers yet.
#[test]
pub(crate) fn a_question_before_the_layout_keeps_the_buffers() {
    type Question = fn(&mut TextPainter, &mut TextContext);
    fn ask(painter: &TextPainter, context: &mut TextContext, sizing: &TextSizing) -> bool {
        let width = TextMeasurement::new(context, sizing).max_intrinsic_width(painter);
        width.is_ok()
    }
    let questions: [(&str, Question); 3] = [
        ("of a text that changes again", |painter, context| {
            assert!(ask(painter, context, &TextSizing::fixed()));
            painter.set_text(Some(TextSpan::new("Total: 12").into()));
        }),
        (
            "of a text that changes again, under another sizing",
            |painter, context| {
                let larger = TextSizing::linear(1.5).expect("a factor");
                assert!(ask(painter, context, &larger));
                painter.set_text(Some(TextSpan::new("Total: 12").into()));
            },
        ),
        ("without an answer yet", |painter, context| {
            let (unanswered, _admission) = TextSizing::captured();
            assert!(!ask(painter, context, &unanswered));
        }),
    ];
    let mut context = warm();
    let new = asked_and_laid_out(&mut context, "Total: 10").allocations;
    for (name, question) in questions {
        let mut painter = painter("Total: 10");
        let lay_out = |painter: &mut TextPainter, context: &mut TextContext| {
            painter
                .layout(context, 0.0, 2000.0)
                .expect("the fixture lays out");
        };
        lay_out(&mut painter, &mut context);
        painter.set_text(Some(TextSpan::new("Total: 11").into()));
        question(&mut painter, &mut context);
        let (heap, ()) = HeapCounts::during(|| lay_out(&mut painter, &mut context));
        assert!(
            2 * heap.allocations < new,
            "{name}: {heap:?}, a new one {new}"
        );
    }
}

/// What `held` gives back as it goes.
fn freed<T>(held: T) -> u64 {
    let (heap, ()) = HeapCounts::during(|| drop(held));
    heap.live_bytes.wrapping_neg()
}

/// `text` laid out in a box of 400.
fn wide(text: &TextSpan) -> (&TextSpan, f64) {
    (text, 400.0)
}

/// A painter keeps what one new to its text does, whatever far shorter or longer text, text of
/// more spans or text on more lines it showed before, and however it came to be shorter.
#[test]
pub(crate) fn a_text_does_not_keep_the_room_of_one_unlike_it() {
    let mut context = warm();
    let page = "a page pasted into a field ".repeat(400);
    let (paragraph, line) = (&page[..3_900], &page[..60]);
    let whole = |text: &str| TextSpan::new(text);
    let mut held_after = |texts: &[(&TextSpan, f64)]| {
        let mut painter = painter("");
        for &(text, width) in texts {
            painter.set_text(Some(text.clone().into()));
            painter
                .layout(&mut context, 0.0, width)
                .expect("the fixture lays out");
        }
        freed(painter)
    };
    for (name, before, text) in [
        ("a word after a page", whole(&page), whole("Sent")),
        ("a word after a paragraph", whole(paragraph), whole("Sent")),
        ("a word after a line", whole(line), whole("Sent")),
        ("nothing after a line", whole(line), whole("")),
        (
            "a paragraph after a word",
            whole("Loading"),
            whole(paragraph),
        ),
        ("one span after many", in_words(line), whole(&page[3..60])),
        ("many spans after one", whole(line), in_words(&page[3..60])),
        (
            "one line after one of each letter",
            whole(&"a\n".repeat(30)),
            whole(line),
        ),
    ] {
        assert_eq!(
            held_after(&[wide(&before), wide(&text)]),
            held_after(&[wide(&text)]),
            "{name}"
        );
    }
    // Each is near the one before it and not the first.
    let steps = [60, 40, 24, 16, 10].map(|length| whole(&page[..length]));
    let steps: Vec<_> = steps.iter().map(wide).collect();
    assert_eq!(held_after(&steps), held_after(&steps[4..]), "in steps");
    // The second is shaped where the first was, and its lines are of a word each for a while.
    let [first, second, third] = ["a ", "b ", "c "].map(|word| whole(&word.repeat(60)));
    assert_eq!(
        held_after(&[
            wide(&first),
            wide(&second),
            (&second, 1.0),
            wide(&second),
            wide(&third)
        ]),
        held_after(&[wide(&third)]),
        "a text whose lines were many"
    );
}

/// A text measured where a label far shorter was keeps a copy that fits it, and not the buffers a
/// changed label's next value is measured in.
#[test]
pub(crate) fn a_text_measured_after_a_label_unlike_it_keeps_what_it_fills() {
    let mut context = warm();
    let paragraph = "a page pasted into a field ".repeat(40);
    let mut held_after = |texts: &[&str]| {
        let mut painter = painter("");
        for text in texts {
            painter.set_text(Some(TextSpan::new(*text).into()));
            TextMeasurement::new(&mut context, &TextSizing::fixed())
                .max_intrinsic_width(&painter)
                .expect("the fixture measures");
            painter
                .layout(&mut context, 0.0, 400.0)
                .expect("the fixture lays out");
        }
        freed(painter)
    };
    assert_eq!(held_after(&["Sent", &paragraph]), held_after(&[&paragraph]));
}

/// `text` with each word in one of five sizes, the next in the next.
fn in_words(text: &str) -> TextSpan {
    let sizes = [12.0, 13.0, 14.0, 15.0, 16.0].into_iter().cycle();
    let sized = |(word, size)| TextSpan::styled(word, TextStyle::new().with_font_size(size));
    TextSpan::with_children(text.split_inclusive(' ').zip(sizes).map(sized).collect())
}

/// A text laid out again in another size or once the collection has a font more, keeps what
/// one new to it does, as a label and as a text in blocks.
#[test]
pub(crate) fn a_text_shaped_again_keeps_the_heap_it_fills() {
    let fonts = FontCollection::new();
    let mut context = TextContext::new(&fonts);
    bound_shape_cache(&mut context, 0, 0, 0);
    let text = "a text that stands on several lines\n".repeat(60);
    let style = |size| TextStyle::new().with_font_size(size);
    let label = |context: &mut TextContext, painter: &mut TextPainter| {
        painter
            .layout(context, 0.0, 400.0)
            .expect("the fixture lays out");
    };
    let blocks = |context: &mut TextContext, painter: &mut LongTextPainter| {
        painter
            .layout(
                &mut TextMeasurement::new(context, &TextSizing::fixed()),
                0.0,
                400.0,
            )
            .expect("the fixture lays out");
    };
    let new_label = |size| {
        TextPainter::new()
            .with_text(TextSpan::styled(text.as_str(), style(size)))
            .with_text_direction(TextDirection::Ltr)
    };
    let new_blocks = |size| LongTextPainter::new(text.as_str(), style(size), TextDirection::Ltr);

    let mut again = (new_label(14.0), new_blocks(14.0));
    label(&mut context, &mut again.0);
    blocks(&mut context, &mut again.1);
    fonts
        .register_font(include_bytes!("../assets/fonts/probe-mono-100.ttf"))
        .expect("the fixture font loads");
    label(&mut context, &mut again.0);
    blocks(&mut context, &mut again.1);
    let mut new = (new_label(14.0), new_blocks(14.0));
    label(&mut context, &mut new.0);
    blocks(&mut context, &mut new.1);
    assert_eq!(freed(again.0), freed(new.0), "a label after a font");
    assert_eq!(freed(again.1), freed(new.1), "blocks after a font");

    let mut again = (new_label(14.0), new_blocks(14.0));
    label(&mut context, &mut again.0);
    blocks(&mut context, &mut again.1);
    again
        .0
        .set_text(Some(TextSpan::styled(text.as_str(), style(17.0)).into()));
    let _ = again.1.set_style(style(17.0));
    label(&mut context, &mut again.0);
    blocks(&mut context, &mut again.1);
    let mut new = (new_label(17.0), new_blocks(17.0));
    label(&mut context, &mut new.0);
    blocks(&mut context, &mut new.1);
    assert_eq!(freed(again.0), freed(new.0), "a label in another size");
    assert_eq!(freed(again.1), freed(new.1), "blocks in another size");
}

/// A further layout of a kept text is counted with the room its lines grew in, whether it came to
/// them from fewer or from more, and with what a line broken inside joined letters is shaped again
/// as. The buffers of its glyphs are as long as what they hold.
#[test]
pub(crate) fn a_further_layout_is_counted_with_the_room_of_its_lines() {
    let kept = |text: &TextSpan, widths: &[f64]| {
        let fonts = FontCollection::new();
        let probe = include_bytes!("../assets/fonts/probe-arabic-ligature.ttf");
        fonts.register_font(probe).expect("the probe face loads");
        let mut context = TextContext::new(&fonts);
        laid_out(&mut context, "a first text");
        // Shaped twice it is kept, and moved twice to a width so is its layout there.
        for width in widths.iter().flat_map(|&width| [width, width]) {
            let mut shown = painter("");
            shown.set_text(Some(text.clone().into()));
            shown
                .layout(&mut context, 0.0, width)
                .expect("the fixture lays out");
            shown.paint(&mut Canvas::new(), Offset::ZERO);
        }
        let counted = kept_text_bytes(&context);
        let (heap, ()) = HeapCounts::during(|| drop_kept_texts(&mut context));
        (counted, heap.live_bytes.wrapping_neg() as usize)
    };
    let sentence = TextSpan::new("a text that is laid out at several widths ".repeat(8));
    // The letter joins on both sides, and the word has no other place to end a line.
    let word = TextSpan::styled(
        "\u{0633}".repeat(80),
        TextStyle::new().with_font_family("FLUI Probe Arabic"),
    );
    for (text, first, width) in [
        (&sentence, 4_000.0, 300.0),
        (&sentence, 120.0, 300.0),
        (&word, 4_000.0, 300.0),
        (&word, 60.0, 300.0),
        (&word, 4_000.0, 34.0),
        (&word, 36.0, 34.0),
        (&word, 4_000.0, 84.0),
        (&word, 90.0, 84.0),
        (&word, 24.0, 4_000.0),
    ] {
        let ((counted_first, held_first), (counted, held)) =
            (kept(text, &[first]), kept(text, &[first, width]));
        let (counted, held) = (counted - counted_first, held - held_first);
        assert!(
            held_first > 0 && held > 0,
            "both layouts are kept: from {first} to {width}"
        );
        assert!(
            counted >= held && counted_first >= held_first,
            "from {first} to {width}: {counted} bytes counted, {held} held"
        );
    }
}

/// `text` with a box after each of its sentences.
fn with_boxes(text: &str) -> TextSpan {
    text.split_inclusive(". ")
        .fold(TextSpan::new(""), |text, sentence| {
            let placeholder = PlaceholderSpan::fixed(6.0, 6.0, PlaceholderAlignment::Baseline);
            text.with_child(TextSpan::new(sentence))
                .with_child(placeholder)
        })
}

/// The cache of shaped texts counts what its texts hold, painted and laid out at another
/// width: its bound of bytes is a bound of the heap. They hold the same whether a new painter
/// shaped each or one that had another text before.
#[test]
pub(crate) fn the_cache_counts_what_its_texts_hold() {
    let texts =
        |count: usize, text: &dyn Fn(usize) -> String| (0..count).map(text).collect::<Vec<_>>();
    let labels = texts(64, &|row| format!("Customer number {row}"));
    let paragraphs = texts(8, &|row| {
        format!("Paragraph {row} says it in several lines. ").repeat(6)
    });
    let marked = texts(8, &|row| "x\u{301}y\u{323}\u{302} ".repeat(60 + row));
    let stacked = texts(4, &|row| {
        format!("x{} ", "\u{301}".repeat(10)).repeat(12 + row)
    });
    // Long lines, so that what each character keeps outweighs what a line is counted over its own.
    let long = texts(8, &|row| {
        format!("Paragraph {row} says it in few lines. ").repeat(12)
    });
    let of = |style: TextStyle| move |text: &str| TextSpan::styled(text, style.clone());
    let spacing = || TextStyle::new().with_letter_spacing(1.5);
    let plain: &dyn Fn(&str) -> TextSpan = &of(TextStyle::new());
    let bold: &dyn Fn(&str) -> TextSpan = &of(TextStyle::new().with_font_weight(FontWeight::W900));
    let spaced: &dyn Fn(&str) -> TextSpan = &of(spacing());
    let spaced_inside: &dyn Fn(&str) -> TextSpan =
        &|text| TextSpan::with_children(vec![TextSpan::styled(text, spacing())]);
    let (start, justify) = (TextAlign::Start, TextAlign::Justify);
    for (name, texts, span, align, width) in [
        ("labels", &labels, plain, start, 400.0),
        ("words of their own", &labels, &in_words, start, 400.0),
        ("paragraphs", &paragraphs, plain, start, 400.0),
        ("spaced", &long, spaced, start, 1200.0),
        ("a spaced span", &long, spaced_inside, start, 1200.0),
        ("bold", &long, bold, start, 1200.0),
        ("justified", &long, plain, justify, 1200.0),
        ("marks", &marked, plain, start, 1200.0),
        ("stacked marks", &stacked, plain, start, 1200.0),
        ("boxes", &paragraphs, &with_boxes, start, 1200.0),
    ] {
        let [each, one] = [false, true].map(|one_painter| {
            let mut context = TextContext::new(&FontCollection::new());
            laid_out(&mut context, "a first text");
            let mut shown = painter("another text").with_text_align(align);
            // The second round is kept, and the third shares it. The narrower ones have the lines
            // added up, from the table that is then made of where they may end, and the second at
            // a width keeps the layout of it beside the first.
            let shares = [1.0, 1.0, 1.0, 0.95, 0.95, 0.9, 0.85, 0.85];
            for (round, share) in shares.into_iter().enumerate() {
                for text in texts {
                    // Shown once, so the cache keeps none of it and the painter its buffers.
                    let once = one_painter.then(|| format!("{text} in round {round}"));
                    if !one_painter {
                        shown = painter("").with_text_align(align);
                    }
                    for text in once.as_deref().into_iter().chain([text.as_str()]) {
                        shown.set_text(Some(span(text).into()));
                        shown
                            .layout(&mut context, 0.0, share * width)
                            .expect("the fixture lays out");
                    }
                    shown.paint(&mut Canvas::new(), Offset::ZERO);
                }
            }
            drop(shown);
            let counted = kept_text_bytes(&context);
            let (heap, ()) = HeapCounts::during(|| drop_kept_texts(&mut context));
            (counted, heap.live_bytes.wrapping_neg() as usize)
        });
        let (counted, held) = each;
        assert!(
            held > 0 && counted >= held && 3 * counted <= 4 * held,
            "{name}: {counted} bytes counted, {held} held"
        );
        assert_eq!(one, each, "{name}, shaped by one painter");
    }
}

/// The first question about a caret places the lines in a few blocks, however many lines there are,
/// and the next ones ask the heap for nothing. A line described by its characters asks for
/// its runs and the characters of each, no more.
///
/// Red-check: place the clusters in a buffer that starts empty, and it grows as it fills.
/// ```diff
/// src/parley_text/caret.rs
/// -        let mut clusters = Vec::with_capacity(self.kept_text);
/// +        let mut clusters = Vec::new();
/// ```
#[test]
pub(crate) fn a_caret_places_every_line_in_a_few_blocks() {
    let mut context = warm();
    for (script, words) in [
        ("Latin", "a page pasted into a field "),
        ("Arabic", "مرحبا بالعالم "),
    ] {
        let [short, long] = [6, 60].map(|times| {
            let mut painter = painter(&words.repeat(times));
            painter
                .layout(&mut context, 0.0, 200.0)
                .expect("the fixture lays out");
            let (placed, _) =
                HeapCounts::during(|| painter.offset_for_caret(TextPosition::downstream(40)));
            let (asked, _) = HeapCounts::during(|| {
                let at = painter.offset_for_caret(TextPosition::upstream(60));
                let back = painter.position_for_offset(at);
                painter.line_of(back)
            });
            assert_eq!(asked.allocations, 0, "{script}: {asked:?}");
            let (described, lines) = HeapCounts::during(|| painter.line_layouts());
            let runs: usize = lines.iter().map(|line| line.runs.len()).sum();
            let lines = lines.len();
            assert!(
                described.allocations <= (lines + runs + 8) as u64,
                "{script}: {lines} lines of {runs} runs: {described:?}"
            );
            (placed.allocations, lines)
        });
        assert!(long.1 > 8 * short.1, "precondition: {script}: {long:?}");
        assert_eq!(short.0, long.0, "{script}");
        assert!(long.0 <= 4, "{script}: {long:?}");
    }
}
