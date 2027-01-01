//! What a measurement shapes of a text before its layout serves the next measurement and the
//! layout, and answers what a fresh shaping would.

use flui_foundation::TextDirection;
use flui_painting::testing::{PROBE_MONO_100, drop_kept_texts, text_context_shapings};
use flui_painting::typography::{
    TextAlign, TextBaseline, TextOverflow, TextSpan, TextStyle, TextWrap,
};
use flui_painting::{
    TextConstraints, TextContext, TextLayoutError, TextMeasurement, TextMeasurementError,
    TextPainter, TextSizing,
};

use super::text_rewrap::{
    NARROW, PROSE, WIDE, cases, edge_cases, everything, fonts, keeping_nothing, painter,
};

const WIDTHS: [f64; 5] = [WIDE, NARROW, 180.0, WIDE * 40.0, 61.0];

/// What a parent asks of a text before it lays it out, in a box `width` wide.
type Question = fn(&mut TextMeasurement<'_>, &TextPainter, width: f64) -> String;

const QUESTIONS: [Question; 7] = [
    |asker, text, _| format!("max {:?}", asker.max_intrinsic_width(text)),
    |asker, text, _| format!("min {:?}", asker.min_intrinsic_width(text)),
    |asker, text, width| format!("height {:?}", asker.intrinsic_height(text, width)),
    |asker, text, width| {
        let tight = TextConstraints::of_width(width, width);
        format!("tight {:?}", asker.dry_size(text, tight))
    },
    |asker, text, width| {
        let loose = TextConstraints::of_width(0.0, width);
        format!("loose {:?}", asker.dry_size(text, loose))
    },
    |asker, text, width| {
        let low = TextConstraints::of_width(0.0, width).with_max_height(40.0);
        format!("low {:?}", asker.dry_size(text, low))
    },
    |asker, text, width| {
        let loose = TextConstraints::of_width(0.0, width);
        let baseline = asker.dry_baseline(text, loose, TextBaseline::Alphabetic);
        format!("baseline {baseline:?}")
    },
];

/// The answers of `text` to every question, asked one after another.
fn asked(text: &TextPainter, ctx: &mut TextContext, width: f64) -> Vec<String> {
    let fixed = TextSizing::fixed();
    let mut asker = TextMeasurement::new(ctx, &fixed);
    QUESTIONS
        .iter()
        .map(|question| question(&mut asker, text, width))
        .collect()
}

/// The texts of [`cases`] and [`edge_cases`], one painter each.
fn texts() -> Vec<(&'static str, TextPainter, usize)> {
    let edges = edge_cases().into_iter().map(|(name, span)| {
        let len = span.to_plain_text().len();
        (name, painter(span), len)
    });
    cases().into_iter().chain(edges).collect()
}

fn named(name: &str) -> TextPainter {
    let (_, painter, _) = texts()
        .into_iter()
        .find(|(case, ..)| *case == name)
        .expect("the text is listed");
    painter
}

/// A cell of a table asks for its widest and its narrowest width, a dry layout for its height
/// and baseline in a box or two, and then it is laid out: that is one shaping, of a text the
/// context keeps nothing of and of one it would keep the second time.
#[test]
pub(crate) fn a_text_asked_before_its_layout_is_shaped_once() {
    let fonts = fonts();
    let long = PROSE.repeat(60);
    for (context, mut ctx) in [
        ("keeping nothing", keeping_nothing(&fonts)),
        ("keeping texts", TextContext::new(&fonts)),
    ] {
        for (name, text) in [("a label", "Margaret Hamilton"), ("a long text", &*long)] {
            let mut cell = painter(TextSpan::new(text));
            let before = text_context_shapings(&ctx);
            for width in WIDTHS {
                asked(&cell, &mut ctx, width);
            }
            cell.layout(&mut ctx, 0.0, 200.0).expect("lays out");
            assert_eq!(
                text_context_shapings(&ctx) - before,
                1,
                "{name}, a context {context}"
            );
        }
    }
}

/// A paragraph that is laid out answers for other boxes from its own shaping, as one under an
/// `IntrinsicHeight` does at each width the window is dragged through.
#[test]
pub(crate) fn a_text_laid_out_answers_for_other_boxes_without_shaping() {
    let mut ctx = keeping_nothing(&fonts());
    let mut text = painter(TextSpan::new(PROSE.repeat(8)));
    text.layout(&mut ctx, 0.0, WIDE).expect("lays out");
    let before = text_context_shapings(&ctx);
    for width in WIDTHS {
        asked(&text, &mut ctx, width);
        text.layout(&mut ctx, 0.0, width).expect("lays out");
    }
    assert_eq!(text_context_shapings(&ctx) - before, 0);
}

/// Whatever was asked before, in whatever box, the answers are those of a painter asked
/// first, and the layout that follows is that of a painter asked nothing.
#[test]
pub(crate) fn a_text_asked_before_answers_as_a_fresh_one() {
    let fonts = fonts();
    let mut fresh_ctx = keeping_nothing(&fonts);
    for (name, mut text, len) in texts() {
        let mut ctx = keeping_nothing(&fonts);
        for laid_out in [false, true] {
            for width in WIDTHS {
                let answers = asked(&text, &mut ctx, width);
                // A painter of its own for each question, so none starts from another's.
                let fixed = TextSizing::fixed();
                let mut asker = TextMeasurement::new(&mut fresh_ctx, &fixed);
                let fresh: Vec<String> = QUESTIONS
                    .iter()
                    .map(|question| question(&mut asker, &named(name), width))
                    .collect();
                assert_eq!(
                    answers, fresh,
                    "{name} in a box {width} wide, laid out: {laid_out}"
                );
            }
            let width = if laid_out { NARROW } else { WIDE };
            text.layout(&mut ctx, 0.0, width).expect("lays out");
            let mut fresh = named(name);
            fresh.layout(&mut fresh_ctx, 0.0, width).expect("lays out");
            assert_eq!(
                everything(&text, &mut ctx, len),
                everything(&fresh, &mut fresh_ctx, len),
                "{name} laid out {width} wide after it was asked"
            );
        }
    }
}

/// Asking about other boxes leaves the layout the painter has as it was.
#[test]
pub(crate) fn asking_moves_no_line_of_the_layout() {
    let mut ctx = keeping_nothing(&fonts());
    for (name, mut text, len) in texts() {
        text.layout(&mut ctx, 0.0, 180.0).expect("lays out");
        let laid_out = everything(&text, &mut ctx, len);
        for width in WIDTHS {
            asked(&text, &mut ctx, width);
        }
        assert_eq!(everything(&text, &mut ctx, len), laid_out, "{name}");
    }
}

/// A text or a setting changed after a question is measured and laid out as it is now.
#[test]
pub(crate) fn a_change_after_a_question_is_what_the_next_one_reads() {
    type Change = fn(&mut TextPainter);
    let changes: [(&str, Change); 9] = [
        ("text", |text| {
            text.set_text(Some(TextSpan::new("Other words.").into()));
        }),
        ("align", |text| {
            text.set_text_align(TextAlign::Justify);
        }),
        ("direction", |text| {
            text.set_text_direction(Some(TextDirection::Rtl));
        }),
        ("scale", |text| text.set_text_scale_factor(1.5)),
        ("weight", |text| text.set_font_weight_adjustment(300)),
        ("max lines", |text| text.set_max_lines(Some(1))),
        ("wrap", |text| {
            text.set_wrap(TextWrap::NoWrap);
        }),
        ("overflow", |text| {
            text.set_overflow(TextOverflow::Ellipsis);
        }),
        ("size", |text| {
            let sized = TextStyle::new().with_font_size(30.0);
            text.set_text(Some(TextSpan::new(PROSE).with_style(sized).into()));
        }),
    ];
    let fonts = fonts();
    for (name, change) in changes {
        let mut ctx = keeping_nothing(&fonts);
        let mut asked_before = painter(TextSpan::new(PROSE));
        asked(&asked_before, &mut ctx, NARROW);
        change(&mut asked_before);
        let mut fresh = painter(TextSpan::new(PROSE));
        change(&mut fresh);
        assert_eq!(
            asked(&asked_before, &mut ctx, NARROW),
            asked(&fresh, &mut keeping_nothing(&fonts), NARROW),
            "{name}, asked again"
        );
        asked_before
            .layout(&mut ctx, 0.0, NARROW)
            .expect("lays out");
        fresh.layout(&mut ctx, 0.0, NARROW).expect("lays out");
        let len = "Other words.".len();
        assert_eq!(
            everything(&asked_before, &mut ctx, len),
            everything(&fresh, &mut ctx, len),
            "{name}, laid out"
        );
    }
}

/// A question asked with other fonts or in another size than the last one is not answered from
/// what the last one shaped.
#[test]
pub(crate) fn a_question_under_other_fonts_or_sizes_is_shaped_for_them() {
    let fonts = fonts();
    let mut ctx = keeping_nothing(&fonts);
    let style = TextStyle::new().with_font_family("FLUI Probe Mono");
    let text = painter(TextSpan::new("AAAA").with_style(style));
    let width = |ctx: &mut TextContext, sizing: &TextSizing| {
        TextMeasurement::new(ctx, sizing)
            .max_intrinsic_width(&text)
            .expect("measures")
    };
    let fixed = TextSizing::fixed();
    let fallen_back = width(&mut ctx, &fixed);
    fonts
        .register_font(PROBE_MONO_100)
        .expect("the face registers");
    let mono = width(&mut ctx, &fixed);
    assert_ne!(fallen_back, mono, "the face registered since is the text's");
    let twice = TextSizing::linear(2.0).expect("a finite factor");
    assert_eq!(width(&mut ctx, &twice), mono * 2.0);
    assert_eq!(width(&mut ctx, &fixed), mono);
}

/// A box no text fits in is refused, and so is a sizing without its answers yet. The next question is
/// answered from the same shaping.
#[test]
pub(crate) fn a_refused_question_leaves_the_next_one_its_answer() {
    let mut ctx = keeping_nothing(&fonts());
    let text = painter(TextSpan::new(PROSE));
    let answers = asked(&text, &mut ctx, NARROW);
    let shaped = text_context_shapings(&ctx);
    let refused = TextMeasurement::new(&mut ctx, &TextSizing::fixed())
        .dry_size(&text, TextConstraints::of_width(0.0, f64::NAN));
    assert!(
        matches!(
            refused,
            Err(TextMeasurementError::Layout(
                TextLayoutError::InvalidWidth { .. }
            ))
        ),
        "{refused:?}"
    );
    let (unanswered, _admission) = TextSizing::captured();
    let refused = TextMeasurement::new(&mut ctx, &unanswered).max_intrinsic_width(&text);
    assert!(
        matches!(refused, Err(TextMeasurementError::Pending(_))),
        "{refused:?}"
    );
    assert_eq!(asked(&text, &mut ctx, NARROW), answers);
    assert_eq!(text_context_shapings(&ctx), shaped);
}

/// A measured text holds the sizes it was shaped at, so the next question is answered though
/// nothing else keeps them.
#[test]
pub(crate) fn a_measured_text_is_answered_at_the_sizes_it_was_shaped_at() {
    use flui_foundation::{TextScaleProfile, TextSize, TextSizeRequest};
    let request = TextSizeRequest {
        size: TextSize::try_new(14.0).expect("authored size"),
        profile: TextScaleProfile::Body,
    };
    let (sizing, mut admission) = TextSizing::captured();
    admission.set_warm_capacity(0);
    let mut ctx = keeping_nothing(&fonts());
    let mut text = painter(TextSpan::new(PROSE));
    // Its lines are broken again in another box, which reads the sizes anew.
    text.set_text_align(TextAlign::Justify);

    let cohort = sizing.begin_cohort();
    let attempt = cohort.policy();
    attempt.resolve(request).expect_err("no answer yet");
    admission
        .admit([(request, TextSize::try_new(21.0).expect("answer"))])
        .expect("the first answer");
    let width = TextMeasurement::new(&mut ctx, &attempt)
        .max_intrinsic_width(&text)
        .expect("the text is measured");
    drop((attempt, cohort));

    let size = TextMeasurement::new(&mut ctx, &sizing)
        .dry_size(&text, TextConstraints::of_width(0.0, NARROW))
        .expect("the sizes it was measured at are held");
    assert!(size.width <= NARROW && NARROW < width, "{size:?}, {width}");
}

/// The boxes a page puts a label in as it is resized: ones it fits and ones that break it.
const BOXES_OF_A_LABEL: [f64; 7] = [WIDE, 180.0, 61.0, WIDE, 40.0, 61.0, 180.0];

/// A text on one line is kept as its glyphs and shaped again the first time a box breaks it,
/// asked of it or laid out in, and never after that; in the boxes it fits it is not shaped again.
#[test]
pub(crate) fn a_label_is_shaped_again_once() {
    const TEXT: &str = "Margaret Hamilton";
    type Use = fn(&mut TextPainter, &mut TextContext, f64);
    let lay_out: Use = |text, ctx, width| {
        text.layout(ctx, 0.0, width).expect("lays out");
    };
    let ask: Use = |text, ctx, width| {
        asked(text, ctx, width);
    };
    let ask_and_lay_out: Use = |text, ctx, width| {
        asked(text, ctx, width);
        text.layout(ctx, 0.0, width).expect("lays out");
    };
    let ask_and_stay: Use = |text, ctx, width| {
        asked(text, ctx, width);
        text.layout(ctx, 0.0, WIDE).expect("lays out");
    };
    for align in [TextAlign::Left, TextAlign::Center, TextAlign::Right] {
        let label = || painter(TextSpan::new(TEXT)).with_text_align(align);
        for (name, used) in [
            ("laid out", lay_out),
            ("asked", ask),
            ("asked and laid out", ask_and_lay_out),
            ("asked where it does not stand", ask_and_stay),
        ] {
            let mut ctx = keeping_nothing(&fonts());
            let mut text = label();
            text.layout(&mut ctx, 0.0, WIDE).expect("lays out");
            for width in [180.0, WIDE] {
                used(&mut text, &mut ctx, width);
            }
            assert_eq!(
                text_context_shapings(&ctx),
                1,
                "{name} {align:?}, where it fits"
            );
            for width in BOXES_OF_A_LABEL {
                used(&mut text, &mut ctx, width);
            }
            assert_eq!(
                text_context_shapings(&ctx),
                2,
                "{name} {align:?}, where it does not"
            );
        }

        // Kept from the second painter on, whose label the others share; the first of them in a
        // narrower box shapes the lines, which stand for all.
        let mut ctx = TextContext::new(&fonts());
        let mut texts = [(); 4].map(|()| label());
        for text in &mut texts {
            text.layout(&mut ctx, 0.0, WIDE).expect("lays out");
        }
        assert_eq!(text_context_shapings(&ctx), 2, "{align:?}");
        for width in BOXES_OF_A_LABEL {
            for text in &mut texts {
                text.layout(&mut ctx, 0.0, width).expect("lays out");
            }
        }
        assert_eq!(text_context_shapings(&ctx), 3, "{align:?}, shared");
    }
}

/// A painter that has the lines of a text keeps them in a box the context has it in as a label alone,
/// and shapes nothing more: here the context has dropped its texts, and kept that one again since.
#[test]
pub(crate) fn a_painter_keeps_the_lines_only_it_has() {
    // A no-break space has no script whose letters a known style sets alone: its label is Parley's.
    const TEXT: &str = "Margaret H.\u{a0}Hamilton";
    let shaped_after = |lay_out: fn(&mut TextContext, &mut TextPainter)| {
        let mut ctx = TextContext::new(&fonts());
        let mut text = painter(TextSpan::new(TEXT));
        for width in [WIDE, 61.0] {
            text.layout(&mut ctx, 0.0, width).expect("lays out");
        }
        drop_kept_texts(&mut ctx);
        let _shown = [(); 2].map(|()| {
            let mut shown = painter(TextSpan::new(TEXT));
            shown.layout(&mut ctx, 0.0, WIDE).expect("lays out");
            shown
        });
        let shapings = text_context_shapings(&ctx);
        lay_out(&mut ctx, &mut text);
        text_context_shapings(&ctx) - shapings
    };
    let by_another = shaped_after(|ctx, _| {
        painter(TextSpan::new(TEXT))
            .layout(ctx, 0.0, 61.0)
            .expect("lays out");
    });
    assert_eq!(by_another, 1, "the context has the label alone");
    let by_the_one = shaped_after(|ctx, text| {
        for width in [WIDE, 61.0, WIDE, 40.0, WIDE] {
            text.layout(ctx, 0.0, width).expect("lays out");
        }
    });
    assert_eq!(by_the_one, 0);
}

/// A label a measurement was lent answers the layout after it, though the context has dropped its own.
#[test]
pub(crate) fn a_measured_label_is_laid_out_as_it_is() {
    for width in [WIDE, 180.0] {
        let mut ctx = TextContext::new(&fonts());
        let label = || painter(TextSpan::new("Margaret Hamilton"));
        let _shown = [(); 2].map(|()| {
            let mut text = label();
            text.layout(&mut ctx, 0.0, WIDE).expect("lays out");
            text
        });
        let mut text = label();
        TextMeasurement::new(&mut ctx, &TextSizing::fixed())
            .dry_size(&text, TextConstraints::of_width(0.0, WIDE))
            .expect("measures");
        drop_kept_texts(&mut ctx);
        text.layout(&mut ctx, 0.0, width).expect("lays out");
        assert_eq!(text_context_shapings(&ctx), 2, "in {width}");
    }
}
