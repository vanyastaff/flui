//! A line broken at a soft hyphen (U+00AD) ends with a hyphen, which its box has room for.
//!
//! What such a line shows is compared with the same text that has the hyphen and a hard break
//! written in it.

use flui_foundation::TextDirection;
use flui_foundation::geometry::Size;
use flui_painting::styling::Color;
use flui_painting::typography::{
    FontWeight, Hyphens, InlineSpan, PlaceholderAlignment, PlaceholderDimensions, PlaceholderSpan,
    TextAlign, TextIndent, TextOverflow, TextPosition, TextSpan, TextStyle,
};
use flui_painting::{
    Invalidation, MeasuringCanvas, TextConstraints, TextContext, TextMeasurement, TextPainter,
    TextSizing,
};

use super::text_rewrap::{everything, extent, fonts, keeping_nothing, painted, painter};

/// The glyphs `painter` paints that ink, line after line: each baseline, id and place.
fn inked(painter: &TextPainter) -> Vec<(f32, u16, f32)> {
    let blank = {
        let mut ctx = TextContext::new(&fonts());
        let mut space = super::text_rewrap::painter(TextSpan::new(" "));
        space.layout(&mut ctx, 0.0, 100.0).expect("lays out");
        let space = painted(&space);
        space
            .runs()
            .flat_map(|run| run.glyphs().to_vec())
            .next()
            .expect("a glyph")
            .id
    };
    painted(painter)
        .runs()
        .flat_map(|run| {
            let baseline = run.baseline();
            run.glyphs()
                .iter()
                .filter(|glyph| glyph.id != blank)
                .map(|glyph| (baseline, glyph.id, glyph.x))
                .collect::<Vec<_>>()
        })
        .collect()
}

fn width_of(text: &str, ctx: &mut TextContext) -> f64 {
    let mut painter = painter(TextSpan::new(text));
    painter.layout(ctx, 0.0, f64::INFINITY).expect("lays out");
    painter.width()
}

/// Red-check: align the line as if nothing stood past its text.
/// ```diff
/// src/parley_text/shape/hyphen.rs
/// -                breaker.set_prior_line_width(box_width - hyphen);
/// +                breaker.set_prior_line_width(box_width);
/// ```
#[test]
fn a_line_broken_at_a_soft_hyphen_ends_with_a_hyphen() {
    let mut ctx = TextContext::new(&fonts());
    let first = width_of("inter\u{2010}", &mut ctx);
    let width = first.max(width_of("national", &mut ctx)) + 1.0;
    for align in [TextAlign::Start, TextAlign::Center, TextAlign::End] {
        let mut soft = painter(TextSpan::new("inter\u{ad}national")).with_text_align(align);
        let mut written = painter(TextSpan::new("inter\u{2010}\nnational")).with_text_align(align);
        soft.layout(&mut ctx, width, width).expect("lays out");
        written.layout(&mut ctx, width, width).expect("lays out");
        assert_eq!(inked(&soft), inked(&written), "{align:?}");
        let widths = |painter: &TextPainter| {
            let lines = painter.line_metrics();
            lines.iter().map(|line| line.width).collect::<Vec<_>>()
        };
        assert_eq!(widths(&soft), widths(&written), "{align:?}");
        // Before the break the caret stands past the hyphen, as past the written one.
        let caret = |painter: &TextPainter, break_at: &str| {
            painter.offset_for_caret(TextPosition::upstream(break_at.len()))
        };
        assert_eq!(
            caret(&soft, "inter\u{ad}"),
            caret(&written, "inter\u{2010}"),
            "{align:?}"
        );
    }
    let mut whole = painter(TextSpan::new("inter\u{ad}national"));
    whole.layout(&mut ctx, 0.0, 500.0).expect("lays out");
    assert_eq!(inked(&whole).len(), "international".len());
}

/// Red-check: take the break whatever its hyphen does.
/// ```diff
/// src/parley_text/shape/hyphen.rs
/// -            leaves |= metrics.advance + hyphen.advance > width - metrics.indent;
/// +            leaves |= false;
/// ```
#[test]
fn a_break_whose_hyphen_does_not_fit_is_not_taken() {
    let mut ctx = TextContext::new(&fonts());
    let text = "an inter\u{ad}national";
    let with_hyphen = width_of("an inter\u{2010}", &mut ctx);
    let lines_at = |width: f64, ctx: &mut TextContext| {
        let mut painter = painter(TextSpan::new(text));
        painter.layout(ctx, 0.0, width).expect("lays out");
        assert!(
            painter.width() <= width,
            "nothing leaves a box {width} wide"
        );
        let top = painted(&painter).runs().next().expect("a run").baseline();
        let glyphs = inked(&painter);
        glyphs
            .iter()
            .filter(|(baseline, ..)| *baseline == top)
            .count()
    };
    assert_eq!(lines_at(with_hyphen, &mut ctx), "aninter-".len());
    assert_eq!(lines_at(with_hyphen - 0.5, &mut ctx), "an".len());
}

/// Red-check: count no hyphen.
/// ```diff
/// src/parley_text/shape/hyphen.rs
/// -    with_hyphens.min(widest.max(narrowest))
/// +    narrowest
/// ```
#[test]
fn the_narrowest_width_has_room_for_the_hyphen() {
    let mut ctx = TextContext::new(&fonts());
    let mut soft = painter(TextSpan::new("international\u{ad}ly"));
    soft.layout(&mut ctx, 0.0, 500.0).expect("lays out");
    let narrowest = soft.min_intrinsic_width(&mut ctx).expect("measures");
    assert_eq!(
        narrowest,
        width_of("international\u{2010}", &mut ctx).min(width_of("internationally", &mut ctx))
    );
    let mut long = painter(TextSpan::new("inter\u{ad}national\u{ad}isation"));
    long.layout(&mut ctx, 0.0, 500.0).expect("lays out");
    let narrowest = long.min_intrinsic_width(&mut ctx).expect("measures");
    assert_eq!(narrowest, width_of("national\u{2010}", &mut ctx));
    long.layout(&mut ctx, 0.0, narrowest).expect("lays out");
    assert_eq!(long.line_metrics().len(), 3, "no part is cut");
}

/// The narrowest width has room for a hyphen beside the indent of its own line: the first of a
/// paragraph, a later one, or the first behind a hard break.
#[test]
fn the_narrowest_width_has_room_for_an_indent_beside_the_hyphen() {
    let mut ctx = TextContext::new(&fonts());
    let part = width_of("national\u{2010}", &mut ctx);
    let whole = width_of("nationally", &mut ctx);
    // An indent of one is as wide as the text is large, 14 pixels.
    for (text, indent, expected) in [
        ("a\nnational\u{ad}ly", TextIndent::EachParagraph(1.0), 14.0),
        ("a\nnational\u{ad}ly", TextIndent::Hanging(1.0), 0.0),
        ("a national\u{ad}ly", TextIndent::Hanging(1.0), 14.0),
        ("a national\u{ad}ly", TextIndent::EachParagraph(1.0), 0.0),
    ] {
        let mut soft = painter(TextSpan::new(text)).with_indent(indent);
        soft.layout(&mut ctx, 0.0, 500.0).expect("lays out");
        let narrowest = soft.min_intrinsic_width(&mut ctx).expect("measures");
        let wanted = (part + expected).max(14.0 + width_of("a", &mut ctx));
        assert!(
            (narrowest - wanted).abs() < 0.01 && narrowest < whole + 14.0,
            "{text:?}, {indent:?}: {narrowest}, not {wanted}"
        );
    }
}

#[test]
fn a_hyphen_is_set_and_filled_as_the_text_it_ends() {
    let mut ctx = TextContext::new(&fonts());
    let styled = |text: &str| {
        let red = TextStyle::new().with_font_size(30.0).with_color(Color::RED);
        TextSpan::new("an ").with_child(TextSpan::new(text).with_style(red))
    };
    let mut written = painter(styled("inter\u{2010}\nnational"));
    written.layout(&mut ctx, 0.0, 500.0).expect("lays out");
    let mut soft = painter(styled("inter\u{ad}national"));
    let width = written.width() + 1.0;
    soft.layout(&mut ctx, 0.0, width).expect("lays out");
    assert_eq!(inked(&soft), inked(&written));
    let last_of_line = |painter: &TextPainter| {
        let paragraph = painted(painter);
        let top = paragraph.runs().next().expect("a run").baseline();
        let run = paragraph
            .runs()
            .filter(|run| run.baseline() == top)
            .last()
            .expect("a run");
        (run.font_size(), format!("{:?}", run.fill()))
    };
    assert_eq!(last_of_line(&soft), last_of_line(&written));
}

/// The hyphen is as wide as the letters beside it are thick: a face made bolder than it is has a
/// bolder one, and the line stands where one with a written hyphen does.
#[test]
fn a_hyphen_is_as_bold_as_the_text_it_ends() {
    let mut ctx = TextContext::new(&fonts());
    let lines_of = |text: &str, ctx: &mut TextContext, width: f64| {
        let bold = TextStyle::new().with_font_weight(FontWeight::W900);
        let mut painter = painter(TextSpan::styled(text, bold)).with_text_align(TextAlign::End);
        painter.layout(ctx, width, width).expect("lays out");
        let widths = painter.line_metrics();
        let widths = widths.iter().map(|line| line.width).collect::<Vec<_>>();
        (inked(&painter), widths)
    };
    let (soft, written) = (
        lines_of("inter\u{ad}national", &mut ctx, 80.0),
        lines_of("inter\u{2010}\nnational", &mut ctx, 80.0),
    );
    // Summed in another order, the last bits of a place are others.
    let near = |a: f32, b: f32| (a - b).abs() < 0.001;
    let same = soft.0.len() == written.0.len()
        && std::iter::zip(&soft.0, &written.0)
            .all(|(a, b)| (a.0, a.1) == (b.0, b.1) && near(a.2, b.2));
    assert!(same, "{soft:?}, not {written:?}");
    let widths = std::iter::zip(&soft.1, &written.1);
    assert!(widths.into_iter().all(|(a, b)| (a - b).abs() < 0.001));
}

/// What a line with a hyphen is measured to draw holds what it paints, and its ink is not told
/// before it is painted: the layout has a hidden glyph where the hyphen stands.
///
/// Red-check: take the ink of the text for the ink of the line.
/// ```diff
/// src/parley_text/shape/display.rs
/// -        self.counted.is_none() && self.cutting.is_none() && !self.ends_with_a_hyphen()
/// +        self.counted.is_none() && self.cutting.is_none()
/// ```
#[test]
fn a_hyphen_is_measured_with_its_line() {
    let mut ctx = TextContext::new(&fonts());
    // The first line is the longer one. The letters of the second do not join.
    let arabic = "\u{62f}\u{627}\u{631}\u{62f}";
    for (word, rest, direction) in [
        ("international", "ly", TextDirection::Ltr),
        (arabic, "\u{62f}", TextDirection::Rtl),
    ] {
        let text = TextSpan::new(format!("{word}\u{ad}{rest}"));
        let mut soft = painter(text).with_text_direction(direction);
        let width = width_of(&format!("{word}\u{2010}"), &mut ctx) + 0.5;
        soft.layout(&mut ctx, 0.0, width).expect("lays out");
        let measured = extent(&mut MeasuringCanvas::new(), &soft);
        let drawn = painted(&soft).ink_bounds().expect("a face with bounds");
        assert_eq!(soft.line_metrics().len(), 2, "{word}");
        assert!(measured.contains_rect(&drawn), "{measured:?}, {drawn:?}");
        assert_eq!(soft.ink_bounds(), None, "{word}");
    }
}

/// A face without U+2010 ends the line with its hyphen-minus.
#[test]
fn a_face_without_a_hyphen_shows_its_hyphen_minus() {
    let mut roboto = include_bytes!("../assets/fonts/Roboto-Regular.ttf").to_vec();
    // The group of its character map from U+200A to U+2014, which now ends at U+200F.
    let group = [0x200a_u32, 0x2014, 0x455].map(u32::to_be_bytes).concat();
    let at = roboto
        .windows(group.len())
        .position(|bytes| bytes == group)
        .expect("the group is in the font");
    roboto[at + 4..at + 8].copy_from_slice(&0x200f_u32.to_be_bytes());
    let fonts = fonts();
    fonts.register_font(roboto).expect("the font loads");
    let mut ctx = TextContext::new(&fonts);
    let mut inked_of = |text: &str| {
        let style = TextStyle::new().with_font_family("Roboto");
        let mut painter = painter(TextSpan::styled(text, style));
        painter.layout(&mut ctx, 60.0, 60.0).expect("lays out");
        inked(&painter)
    };
    assert_eq!(
        inked_of("inter\u{ad}national"),
        inked_of("inter-\nnational")
    );
}

#[test]
fn a_right_to_left_line_has_its_hyphen_at_its_left() {
    let mut ctx = TextContext::new(&fonts());
    // Letters that do not join the next one: no form changes at the break.
    let word = "\u{62f}\u{627}\u{631}\u{62f}";
    let text = format!("{word}\u{ad}{word}");
    let width = width_of(word, &mut ctx) * 1.7;
    let mut soft = painter(TextSpan::new(text)).with_text_direction(TextDirection::Rtl);
    soft.layout(&mut ctx, width, width).expect("lays out");
    let lines = soft.line_metrics();
    assert_eq!(lines.len(), 2);
    assert!(lines[0].width > lines[1].width, "the first has a hyphen");
    let glyphs = inked(&soft);
    let of_line = |line: usize| {
        let mut baselines = glyphs
            .iter()
            .map(|(baseline, ..)| *baseline)
            .collect::<Vec<_>>();
        baselines.dedup();
        let of_line = glyphs
            .iter()
            .filter(|(baseline, ..)| *baseline == baselines[line]);
        of_line.map(|(_, id, x)| (*id, *x)).collect::<Vec<_>>()
    };
    let (first, second) = (of_line(0), of_line(1));
    assert_eq!(first.len(), second.len() + 1);
    assert_eq!(
        first[1..],
        second[..],
        "the letters stand at the right edge"
    );
    assert!((f64::from(first[0].1) - lines[0].left).abs() < 0.01);
}

#[test]
fn a_cut_line_has_no_hyphen_inside_it() {
    let mut ctx = TextContext::new(&fonts());
    let set = |text: &str| {
        painter(TextSpan::new(text))
            .with_max_lines(Some(1))
            .with_overflow(TextOverflow::Ellipsis)
    };
    let (mut soft, mut plain) = (set("inter\u{ad}national"), set("international"));
    soft.layout(&mut ctx, 0.0, 60.0).expect("lays out");
    plain.layout(&mut ctx, 0.0, 60.0).expect("lays out");
    assert_eq!(inked(&soft), inked(&plain));
}

/// Texts whose lines are not told by their width alone: blank lines after a hyphen, a mark on the
/// space a line ends with, a soft hyphen inside a ligature, two in a row, one that ends the text.
///
/// Red-check: tell no line that ends with a hyphen, and one leaves its box.
/// ```diff
/// src/parley_text/shape/hyphen.rs
/// -        let may = line.reason == BreakReason::Regular && line.metrics.hanging_advance == 0.0;
/// +        let may = false;
/// ```
#[test]
fn every_text_stands_in_every_box_as_it_does_laid_out_there() {
    let texts = [
        "inter\u{ad}national\n\n\n",
        "in\u{ad}ter\u{ad}na\u{ad}tion\r\n\r\n\n\nin\u{ad}ter\u{ad}na\u{ad}tion\u{ad}al",
        "an inter\u{ad}na \u{301}yyyy",
        "scuf\u{ad}fling of\u{ad}fice baf\u{ad}fling dif\u{ad}fi\u{ad}culty",
        "in\u{ad}\u{ad}ter \u{200b}\u{ad}na",
        "a b international\u{ad}",
        "AV\u{ad}AV To\u{ad}To \u{62f}\u{627}\u{631}\u{ad}\u{62f}\u{627} in\u{ad}ter",
        "\u{ad}inter\u{ad} national\u{ad}\nly",
    ];
    let (fonts, mut measuring) = (fonts(), MeasuringCanvas::new());
    let tight = TextStyle::new().with_letter_spacing(-6.0);
    let mut spans: Vec<TextSpan> = texts.map(TextSpan::new).into();
    // Letters that move the pen back, and a box in the text.
    spans.push(
        TextSpan::new(
            "mmmmmmmm\u{ad}llllllllllllllllllll\u{ad}mmmm\u{ad}mmmmmmmm\u{ad}llll\u{ad}mmmm",
        )
        .with_style(tight),
    );
    spans.push(
        TextSpan::new("in\u{ad}ter ")
            .with_child(PlaceholderSpan::fixed(
                50.0,
                10.0,
                PlaceholderAlignment::Baseline,
            ))
            .with_child(TextSpan::new(
                "in\u{ad}ter\u{ad}na\u{ad}tion\u{ad}al in\u{ad}ter",
            )),
    );
    for span in spans {
        let text = InlineSpan::from(span.clone()).to_plain_text();
        for align in [
            TextAlign::Start,
            TextAlign::Center,
            TextAlign::End,
            TextAlign::Justify,
        ] {
            let set = || painter(span.clone()).with_text_align(align);
            let (mut ctx, mut fresh_ctx) = (TextContext::new(&fonts), keeping_nothing(&fonts));
            let mut moved = set();
            for step in 0..60 {
                let width = f64::from(step).mul_add(2.7, 1.0);
                let mut fresh = set();
                moved.layout(&mut ctx, width, width).expect("lays out");
                fresh
                    .layout(&mut fresh_ctx, width, width)
                    .expect("lays out");
                assert_eq!(
                    everything(&moved, &mut ctx, text.len()),
                    everything(&fresh, &mut fresh_ctx, text.len()),
                    "{text:?} {align:?} at {width}"
                );
                let measured = extent(&mut measuring, &moved);
                let drawn = painted(&moved).ink_bounds().expect("Roboto has bounds");
                assert!(
                    measured.contains_rect(&drawn),
                    "{text:?} {align:?} at {width}: {measured:?} is measured and {drawn:?} drawn"
                );
                let narrowest = fresh.min_intrinsic_width(&mut fresh_ctx).expect("measures");
                let lines = fresh.line_metrics();
                let widest = lines.iter().map(|line| line.width).fold(0.0, f64::max);
                assert!(
                    width < narrowest || widest <= width + 0.01,
                    "{text:?} {align:?}: a line {widest} wide in a box of {width}"
                );
                if align == TextAlign::End && width >= narrowest {
                    for line in lines.iter().filter(|line| line.width > 0.0) {
                        let right = line.left + line.width;
                        assert!(
                            (right - width).abs() < 0.01,
                            "{text:?}: a line ends at {right} in a box of {width}"
                        );
                    }
                }
            }
        }
    }
}

/// A soft hyphen that ends the text shows nothing, and takes no room.
#[test]
fn a_soft_hyphen_at_the_end_of_the_text_takes_no_room() {
    let mut ctx = TextContext::new(&fonts());
    let mut soft = painter(TextSpan::new("a b international\u{ad}"));
    soft.layout(&mut ctx, 0.0, 500.0).expect("lays out");
    let narrowest = soft.min_intrinsic_width(&mut ctx).expect("measures");
    assert_eq!(narrowest, width_of("international", &mut ctx));
}

/// A box that is one word with the part before a soft hyphen counts in the least width.
#[test]
fn the_narrowest_width_has_room_for_a_box_beside_the_hyphen() {
    let mut ctx = TextContext::new(&fonts());
    let object = PlaceholderSpan::fixed(50.0, 10.0, PlaceholderAlignment::Baseline);
    // U+2060 keeps the word on the line of the box.
    let word = TextSpan::new("\u{2060}in\u{ad}ter");
    let mut soft = painter(TextSpan::new("").with_child(object).with_child(word));
    soft.layout(&mut ctx, 0.0, 500.0).expect("lays out");
    let narrowest = soft.min_intrinsic_width(&mut ctx).expect("measures");
    assert_eq!(narrowest, 50.0 + width_of("in\u{2010}", &mut ctx));
}

/// A text whose hyphens are hidden breaks at its soft hyphens as the words written apart do, in a
/// box with no room for a hyphen.
///
/// Red-check: show the hyphen all the same.
/// ```diff
/// src/parley_text/shape/hyphen.rs
/// -        if of.hyphens == Hyphens::Hidden || line.break_reason() != BreakReason::Regular {
/// +        if line.break_reason() != BreakReason::Regular {
/// ```
#[test]
fn a_hidden_hyphen_shows_nothing_and_takes_no_room() {
    let mut ctx = TextContext::new(&fonts());
    let parts = ["inter", "national", "isation"].map(|part| width_of(part, &mut ctx));
    let widest = parts.into_iter().fold(0.0, f64::max);
    let aligned = [
        TextAlign::Start,
        TextAlign::Center,
        TextAlign::End,
        TextAlign::Justify,
    ];
    for align in aligned {
        let set = |text: &str| painter(TextSpan::new(text)).with_text_align(align);
        let mut hidden = set("inter\u{ad}national\u{ad}isation").with_hyphens(Hyphens::Hidden);
        let mut written = set("inter\nnational\nisation");
        hidden.layout(&mut ctx, widest, widest).expect("lays out");
        written.layout(&mut ctx, widest, widest).expect("lays out");
        assert_eq!(inked(&hidden), inked(&written), "{align:?}");
        let widths = |painter: &TextPainter| {
            let lines = painter.line_metrics();
            lines.iter().map(|line| line.width).collect::<Vec<_>>()
        };
        assert_eq!(widths(&hidden), widths(&written), "{align:?}");
        let narrowest = hidden.min_intrinsic_width(&mut ctx).expect("measures");
        assert_eq!(narrowest, widest);
    }
}

/// Two texts that differ in their hyphens alone are laid out apart, by one context and by one
/// painter that changes.
///
/// Red-check: set the hyphens and keep the layout.
/// ```diff
/// src/text_painter.rs
/// -        self.hyphens = hyphens;
/// -        self.mark_needs_layout();
/// +        self.hyphens = hyphens;
/// ```
#[test]
fn a_text_is_kept_apart_from_the_same_one_with_other_hyphens() {
    let (fonts, mut measuring) = (fonts(), MeasuringCanvas::new());
    let mut ctx = TextContext::new(&fonts);
    let set = |hyphens| painter(TextSpan::new("inter\u{ad}national")).with_hyphens(hyphens);
    let mut lay_out = |painter: &mut TextPainter| {
        painter.layout(&mut ctx, 0.0, 62.0).expect("lays out");
        let measured = extent(&mut measuring, painter);
        (
            inked(painter),
            painter.min_intrinsic_width(&mut ctx),
            measured,
        )
    };
    let shown = lay_out(&mut set(Hyphens::Manual));
    let hidden = lay_out(&mut set(Hyphens::Hidden));
    assert_eq!(shown.0.len(), "inter-national".len());
    assert_eq!(hidden.0.len(), "international".len());
    assert!(shown.1.is_ok() && hidden.1.is_ok());

    let mut changed = set(Hyphens::Manual);
    for (hyphens, expected) in [
        (Hyphens::Manual, &shown),
        (Hyphens::Hidden, &hidden),
        (Hyphens::Manual, &shown),
    ] {
        let impact = changed.set_hyphens(hyphens);
        let told = lay_out(&mut changed);
        assert_eq!(told.0, expected.0, "{hyphens:?} after {impact:?}");
        assert_eq!(told.1.ok(), expected.1.as_ref().ok().copied());
        assert_eq!(told.2, expected.2);
        assert_eq!(changed.set_hyphens(hyphens), Invalidation::None);
    }
}

/// The lines above one an ellipsis cuts keep no room for a hidden hyphen either.
///
/// Red-check: break the lines above the cut one as if they showed it.
/// ```diff
/// src/parley_text/shape/cutting.rs
/// -            break_above(layout, of, width, limit - 1, None);
/// +            let shown = Hyphenated { hyphens: crate::typography::Hyphens::Manual, ..of };
/// +            break_above(layout, shown, width, limit - 1, None);
/// ```
#[test]
fn a_hidden_hyphen_takes_no_room_above_a_cut_line() {
    let mut ctx = TextContext::new(&fonts());
    let width = width_of("national", &mut ctx);
    let set = |text: &str| {
        painter(TextSpan::new(text))
            .with_max_lines(Some(2))
            .with_overflow(TextOverflow::Ellipsis)
    };
    let mut hidden = set("national\u{ad}internationalisation").with_hyphens(Hyphens::Hidden);
    let mut written = set("national\ninternationalisation");
    hidden.layout(&mut ctx, 0.0, width).expect("lays out");
    written.layout(&mut ctx, 0.0, width).expect("lays out");
    assert!(hidden.hidden_text().next().is_some(), "the text is cut");
    assert_eq!(inked(&hidden), inked(&written));
}

/// Red-check: count the hyphen once the box beside it has changed.
/// ```diff
/// src/parley_text/shape_cache.rs
/// -            text: &text,
/// -            hyphens: self.hyphens,
/// +            text: &text,
/// +            hyphens: Hyphens::Manual,
/// ```
#[test]
fn a_box_of_another_size_leaves_the_hyphen_hidden() {
    let mut ctx = TextContext::new(&fonts());
    let text = TextSpan::new("")
        .with_child(PlaceholderSpan::measured(PlaceholderAlignment::Baseline))
        .with_child(TextSpan::new("\u{2060}in\u{ad}ter"));
    let mut hidden = painter(text).with_hyphens(Hyphens::Hidden);
    for side in [50.0, 80.0] {
        TextMeasurement::new(&mut ctx, &TextSizing::fixed())
            .placeholders(&[PlaceholderDimensions::new(Size::new(side, 10.0))])
            .layout(&mut hidden, TextConstraints::of_width(0.0, 500.0))
            .expect("lays out");
        let narrowest = TextMeasurement::new(&mut ctx, &TextSizing::fixed())
            .placeholders(&[PlaceholderDimensions::new(Size::new(side, 10.0))])
            .min_intrinsic_width(&hidden)
            .expect("measures");
        assert_eq!(narrowest, side + width_of("in", &mut ctx));
    }
}
