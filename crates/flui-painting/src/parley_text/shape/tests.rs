use crate::typography::{
    BaselineShift, Hyphens, SharedText, TextIndent, TextOverflow, TextStyle, TextWrap,
};
use flui_foundation::TextDirection;

use super::{ParagraphLayout, ParagraphSpec};
use crate::text_layout::{FontCollection, TextContext};

const WIDTH: f32 = 400.0;

fn shaped(text: &str, direction: TextDirection) -> ParagraphLayout {
    let spans: Vec<(SharedText, Option<TextStyle>)> = vec![(text.into(), None)];
    TextContext::new(&FontCollection::new())
        .shape(&ParagraphSpec {
            font_weight_adjustment: 0,
            spans: &spans,
            inline_boxes: &[],
            default_style: None,
            font_size: 16.0,
            max_width: Some(WIDTH),
            min_width: WIDTH,
            text_align: crate::typography::TextAlign::Start,
            line_height: None,
            language: None,
            direction,
            max_lines: None,
            wrap: TextWrap::Wrap,
            overflow: TextOverflow::Visible,
            hyphens: Hyphens::Manual,
            word_break: crate::typography::WordBreak::Normal,
            indent: TextIndent::None,
            max_height: None,
        })
        .expect("valid fixture shapes")
}

fn first_line_offset(paragraph: &ParagraphLayout) -> f32 {
    paragraph
        .shaping
        .laid_out()
        .get(0)
        .expect("BUG: non-empty text lays out at least one line")
        .metrics()
        .offset
}

/// The explicit direction is the paragraph's bidi base direction, as
/// SkParagraph's is: a Latin-first paragraph under `Rtl` is a
/// right-to-left paragraph whose lines start at the right edge, and a
/// Hebrew-first one under `Ltr` stays left-to-right (`ARCHITECTURE.md`,
/// mapping decision 12).
#[test]
fn the_direction_sets_the_base_direction_and_the_line_start() {
    let ltr = shaped("abc 123 !", TextDirection::Ltr);
    let rtl = shaped("abc 123 !", TextDirection::Rtl);

    assert!(
        first_line_offset(&ltr).abs() < f32::EPSILON,
        "an Ltr line starts at the left edge, got {}",
        first_line_offset(&ltr)
    );
    assert!(
        first_line_offset(&rtl) > 0.0,
        "an Rtl line is pushed toward the right edge, got {}",
        first_line_offset(&rtl)
    );
    assert!(
        !ltr.shaping.is_rtl(),
        "Latin-first text under Ltr is a left-to-right paragraph"
    );
    assert!(
        rtl.shaping.is_rtl(),
        "Latin-first text under Rtl is a right-to-left paragraph"
    );
    assert!(
        !shaped("\u{05E9}\u{05DC}\u{05D5}\u{05DD} abc", TextDirection::Ltr)
            .shaping
            .is_rtl(),
        "Hebrew-first text under Ltr is a left-to-right paragraph"
    );
}

/// On a collection holding the bundled Roboto and an icon face, a glyph the
/// style's family lacks measures in Roboto, the collection's last fallback,
/// not as `.notdef`: Cyrillic in Material Icons measures exactly as Cyrillic
/// in Roboto.
#[test]
fn a_glyph_the_named_family_lacks_measures_in_roboto_on_the_bundled_collection() {
    // The icon face is registered here: a collection holds one only where a
    // package asked for it, and a family the collection lacks would reach
    // Roboto as a generic, not through the fallback this test is about.
    const MATERIAL_ICONS: &[u8] = include_bytes!("../../../assets/fonts/MaterialIcons-Regular.ttf");
    let fonts = FontCollection::new();
    fonts
        .register_font(MATERIAL_ICONS)
        .expect("the icon face loads");
    assert!(fonts.holds("Material Icons"), "the icon family is held");
    let width = |family: &str| {
        let style = TextStyle::new().with_font_family(family);
        let spans: Vec<(SharedText, Option<TextStyle>)> = vec![("Привет".into(), Some(style))];
        TextContext::new(&fonts)
            .shape(&ParagraphSpec {
                font_weight_adjustment: 0,
                spans: &spans,
                inline_boxes: &[],
                default_style: None,
                font_size: 16.0,
                max_width: None,
                min_width: 0.0,
                text_align: crate::typography::TextAlign::Start,
                line_height: None,
                language: None,
                direction: TextDirection::Ltr,
                max_lines: None,
                wrap: TextWrap::Wrap,
                overflow: TextOverflow::Visible,
                hyphens: Hyphens::Manual,
                word_break: crate::typography::WordBreak::Normal,
                indent: TextIndent::None,
                max_height: None,
            })
            .expect("valid fixture shapes")
            .metrics()
            .width
    };
    let roboto = width("Roboto");
    let icons = width("Material Icons");
    assert!(
        (icons - roboto).abs() < 1e-3,
        "Cyrillic in Material Icons measures {icons}, in Roboto {roboto}"
    );
}

fn wrapped(max_lines: Option<usize>) -> ParagraphLayout {
    let spans: Vec<(SharedText, Option<TextStyle>)> = vec![(
        "one two three four five six seven eight nine ten".into(),
        None,
    )];
    TextContext::new(&FontCollection::new())
        .shape(&ParagraphSpec {
            font_weight_adjustment: 0,
            spans: &spans,
            inline_boxes: &[],
            default_style: None,
            font_size: 16.0,
            max_width: Some(60.0),
            min_width: 0.0,
            text_align: crate::typography::TextAlign::Start,
            line_height: Some(20.0),
            language: None,
            direction: TextDirection::Ltr,
            max_lines,
            wrap: TextWrap::Wrap,
            overflow: TextOverflow::Visible,
            hyphens: Hyphens::Manual,
            word_break: crate::typography::WordBreak::Normal,
            indent: TextIndent::None,
            max_height: None,
        })
        .expect("valid fixture shapes")
}

/// `max_lines` stops the metrics at the kept lines: the height covers
/// only them and `truncated` says lines were dropped. Without it the
/// same paragraph reports every line.
#[test]
fn max_lines_truncates_parley_metrics() {
    let full = wrapped(None).metrics();
    assert!(
        full.line_count > 2,
        "the probe must wrap past two lines, got {}",
        full.line_count
    );
    assert!(!full.truncated);

    let kept = wrapped(Some(2)).metrics();
    assert_eq!(kept.line_count, 2);
    assert!(kept.truncated, "dropping lines reports truncation");
    assert!(
        (kept.height - 40.0).abs() < 1e-3,
        "two 20 px lines, got {}",
        kept.height
    );
    assert!(kept.height < full.height);
    assert!(kept.width <= 60.0 + 1e-3);

    let exact = wrapped(Some(full.line_count)).metrics();
    assert!(!exact.truncated, "keeping every line is no truncation");
    assert!((exact.height - full.height).abs() < 1e-3);
}

/// The empty line after the last break leaves with its height alone, and
/// comes back as it was: justified lines stay as wide as they are set. Only
/// the first of two equal answers changes the paragraph.
#[test]
fn the_last_line_is_left_out_and_taken_back() {
    let spans = [("one two three four five six\n".into(), None)];
    let mut paragraph = TextContext::new(&FontCollection::new())
        .shape(&ParagraphSpec {
            font_weight_adjustment: 0,
            spans: &spans,
            inline_boxes: &[],
            default_style: None,
            font_size: 16.0,
            max_width: Some(96.0),
            min_width: 96.0,
            text_align: crate::typography::TextAlign::Justify,
            line_height: Some(20.0),
            language: None,
            direction: TextDirection::Ltr,
            max_lines: None,
            wrap: TextWrap::Wrap,
            overflow: TextOverflow::Visible,
            hyphens: Hyphens::Manual,
            word_break: crate::typography::WordBreak::Normal,
            indent: TextIndent::None,
            max_height: None,
        })
        .expect("the fixture shapes");
    let whole = paragraph.metrics();
    assert!(
        whole.max_line_width > f64::from(paragraph.reach()),
        "a line is set wider than its text"
    );

    assert!(paragraph.leave_last_line_out(true));
    assert!(!paragraph.leave_last_line_out(true));
    let left = paragraph.metrics();
    assert_eq!(left.line_count + 1, whole.line_count);
    assert!((left.height + 20.0 - whole.height).abs() < 1e-3);
    assert!((left.max_line_width - whole.max_line_width).abs() < f64::EPSILON);

    assert!(paragraph.leave_last_line_out(false));
    assert!(!paragraph.leave_last_line_out(false));
    assert_eq!(format!("{:?}", paragraph.metrics()), format!("{whole:?}"));
}

/// The content widths are the widest word and the single-line width,
/// whatever width the paragraph was broken at.
#[test]
fn content_widths_bound_every_break_width() {
    let paragraph = wrapped(None);
    let (min, max) = paragraph.content_widths();
    assert!(min > 0.0 && min < max, "min {min}, max {max}");
    let spans: Vec<(SharedText, Option<TextStyle>)> = vec![("seven".into(), None)];
    let seven = TextContext::new(&FontCollection::new())
        .shape(&ParagraphSpec {
            font_weight_adjustment: 0,
            spans: &spans,
            inline_boxes: &[],
            default_style: None,
            font_size: 16.0,
            max_width: None,
            min_width: 0.0,
            text_align: crate::typography::TextAlign::Start,
            line_height: None,
            language: None,
            direction: TextDirection::Ltr,
            max_lines: None,
            wrap: TextWrap::Wrap,
            overflow: TextOverflow::Visible,
            hyphens: Hyphens::Manual,
            word_break: crate::typography::WordBreak::Normal,
            indent: TextIndent::None,
            max_height: None,
        })
        .expect("valid fixture shapes")
        .metrics()
        .width;
    assert!(
        min >= seven - 1e-3,
        "min {min} covers the word 'seven' ({seven})"
    );
}

/// A font's own decoration metrics are used where they are in range; the
/// values past an em, which a broken font reports, and non-finite ones
/// fall back to an eighteenth of an em.
#[test]
fn decoration_metrics_trust_the_font_only_in_range() {
    use parley::FontMetrics;

    use super::{DecorationMetrics, LinePlacement};

    let size = 72.0;
    let em_18 = 4.0;
    let font = FontMetrics {
        ascent: 66.0,
        x_height: Some(38.0),
        underline_offset: -7.0,
        underline_size: 3.0,
        strikethrough_offset: 20.0,
        strikethrough_size: 5.0,
        descent: 18.0,
        leading: 0.0,
        cap_height: None,
    };
    assert_eq!(
        DecorationMetrics::of(&font, size),
        DecorationMetrics {
            underline: LinePlacement {
                top: 7.0,
                thickness: 3.0
            },
            overline: LinePlacement {
                top: -66.0,
                thickness: 3.0
            },
            line_through: LinePlacement {
                top: -20.0,
                thickness: 5.0
            },
        },
        "a font's metrics in range are its own"
    );

    // 2048 units per em over 18, unscaled: past an em at 72 px.
    let units = 2048.0 / 18.0;
    let out_of_range = FontMetrics {
        underline_offset: units,
        underline_size: units,
        strikethrough_offset: units,
        strikethrough_size: units,
        ..font
    };
    let not_finite = FontMetrics {
        ascent: f32::NAN,
        x_height: Some(f32::INFINITY),
        underline_offset: f32::NAN,
        underline_size: f32::INFINITY,
        strikethrough_offset: f32::NEG_INFINITY,
        strikethrough_size: f32::NAN,
        ..font
    };
    for (fixture, metrics, ascent, x_height) in [
        ("out of range", out_of_range, 66.0, 38.0),
        ("not finite", not_finite, 72.0 * 0.8, 72.0 * 0.5),
    ] {
        assert_eq!(
            DecorationMetrics::of(&metrics, size),
            DecorationMetrics {
                underline: LinePlacement {
                    top: em_18,
                    thickness: em_18
                },
                overline: LinePlacement {
                    top: -ascent,
                    thickness: em_18
                },
                line_through: LinePlacement {
                    top: -(x_height / 2.0) - em_18 / 2.0,
                    thickness: em_18
                },
            },
            "{fixture} metrics fall back"
        );
    }
}

/// The box a text that may be cut says its glyphs ink within holds what its painting inks, for text
/// far off its lines too (ADR-0580).
#[test]
fn a_shifted_text_inks_within_its_measured_box() {
    for (shift, max_width) in [(0.8, 400.0), (-0.5, 400.0), (0.8, 60.0), (-0.5, 60.0)] {
        let shifted = TextStyle::new().with_baseline_shift(BaselineShift::Em(shift));
        let spans: [(SharedText, _); 2] =
            [("on ".into(), None), ("Gg and Gg".into(), Some(shifted))];
        let layout = TextContext::new(&FontCollection::new())
            .shape(
                &ParagraphSpec::new(&spans, 16.0, TextDirection::Ltr)
                    .max_width(max_width)
                    .max_lines(1)
                    .overflow(TextOverflow::Ellipsis),
            )
            .expect("it shapes");
        let measured = layout.ink().expect("the face has bounds");
        let painted = layout
            .to_shaped()
            .ink_bounds()
            .expect("the face has bounds");
        assert_eq!(
            measured.union(&painted),
            measured,
            "{shift} at {max_width}: {painted:?}"
        );
    }
}
