//! Per-UI runtime text contexts over one shared font collection (ADR-0416 §2–§3).
//!
//! Two contexts built from one [`FontCollection`] shape on separate threads
//! and see a face registered after they were built.

use std::sync::Barrier;
use std::thread;

use flui_foundation::TextDirection;
use flui_painting::parley_text::{ParagraphLayout, ParagraphSpec};
use flui_painting::testing::font_collection_holders;
use flui_painting::typography::{FontWeight, SharedText, TextStyle};
use flui_painting::{FontCollection, TextContext, TextLayoutResult};

const PROBE_MONO: &[u8] = include_bytes!("../assets/fonts/probe-mono-100.ttf");
/// Every word is narrower than the widths the tests break at, so no line
/// overflows its width.
const LATIN: &str = "The quick brown fox jumps over the lazy dog and runs back home again.";

fn spec(spans: &[(SharedText, Option<TextStyle>)], max_width: Option<f32>) -> ParagraphSpec<'_> {
    ParagraphSpec::new(spans, 16.0, TextDirection::Ltr).max_width(max_width)
}

fn plain(text: &str) -> Vec<(SharedText, Option<TextStyle>)> {
    vec![(text.into(), None)]
}

fn invalid_direct_shape_size_does_not_unwind(font_size: f32) {
    let mut context = TextContext::new(&FontCollection::new());
    let spans = plain("AAA");
    let mut paragraph = spec(&spans, Some(400.0));
    paragraph.font_size = font_size;
    let result =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| context.shape(&paragraph)));
    let result = result.expect("an invalid public shape request must not panic");
    assert!(matches!(
        result,
        Err(flui_painting::TextLayoutError::InvalidFontSize { .. })
    ));
}

pub(crate) fn direct_shape_zero_size_is_an_ordinary_error() {
    invalid_direct_shape_size_does_not_unwind(0.0);
}

pub(crate) fn direct_shape_negative_size_is_an_ordinary_error() {
    invalid_direct_shape_size_does_not_unwind(-1.0);
}

pub(crate) fn direct_shape_nonfinite_size_is_an_ordinary_error() {
    invalid_direct_shape_size_does_not_unwind(f32::INFINITY);
}

pub(crate) fn direct_shape_finite_size_cannot_publish_nonfinite_metrics() {
    let fonts = FontCollection::new();
    fonts
        .register_font(include_bytes!("../assets/fonts/Roboto-Regular.ttf"))
        .expect("the fixture font loads");
    let mut context = TextContext::new(&fonts);
    let spans = plain("");
    let mut paragraph = spec(&spans, Some(400.0));
    paragraph.font_size = f32::MAX;
    let result =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| context.shape(&paragraph)));
    let result = result.expect("derived metric overflow must be an ordinary error, not panic");
    assert!(matches!(
        result,
        Err(flui_painting::TextLayoutError::InvalidLineHeight { .. })
    ));

    let spans = plain("\n\n");
    let mut paragraph = spec(&spans, Some(400.0));
    paragraph.line_height = Some(f32::MAX);
    let result =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| context.shape(&paragraph)))
            .expect("derived metric overflow must not panic");
    assert!(matches!(
        result,
        Err(flui_painting::TextLayoutError::NonFiniteGeometry)
    ));
}

fn shape(context: &mut TextContext, text: &str, max_width: Option<f32>) -> ParagraphLayout {
    context
        .shape(&spec(&plain(text), max_width))
        .expect("valid fixture shapes")
}

pub(crate) fn aligned_extreme_text_keeps_finite_paint_bounds() {
    let fonts = FontCollection::new();
    fonts
        .register_font(include_bytes!("../assets/fonts/Roboto-Regular.ttf"))
        .expect("the fixture font loads");
    let mut context = TextContext::new(&fonts);
    let spans = plain("A");
    let width = f32::MAX * 0.9;
    let mut paragraph = spec(&spans, Some(width));
    let style = TextStyle::new().with_font_family("Roboto");
    paragraph.default_style = Some(&style);
    paragraph.font_size = f32::MAX / 4.0;
    paragraph.min_width = width;
    paragraph.text_align = flui_painting::typography::TextAlign::Right;
    let layout = context
        .shape(&paragraph)
        .expect("the line geometry is finite");
    let shaped = layout.to_shaped();
    assert!(
        shaped.runs().any(|run| !run.glyphs().is_empty()),
        "the fixture must paint an actual glyph"
    );
    let ink = shaped
        .ink_bounds()
        .expect("the registered face has outline bounds");
    assert!(
        ink.is_finite(),
        "aligned glyph ink must remain finite: {ink:?}"
    );
}

/// The fields a shaped paragraph reports, as one comparable tuple.
fn key(metrics: &TextLayoutResult) -> (f32, f32, usize, f32, f32) {
    (
        ((metrics.width) as f32),
        ((metrics.height) as f32),
        metrics.line_count,
        ((metrics.alphabetic_baseline) as f32),
        ((metrics.ideographic_baseline) as f32),
    )
}

const fn assert_send<T: Send>() {}
const _: () = assert_send::<TextContext>();

/// Two UI runtimes' contexts, each moved to its own thread, agree with the
/// reference layout over repeated shaping. The barrier releases both workers
/// together, but the OS may schedule one to completion before the other runs.
/// Absence of a FLUI lock is enforced by the API and disallowed-types lint;
/// wall-clock overlap cannot prove that contract.
pub(crate) fn two_ui_runtimes_shape_in_parallel() {
    const SHAPES: usize = 200;
    let fonts = FontCollection::new();
    let mut a = TextContext::new(&fonts);
    let b = TextContext::new(&fonts);
    let reference = key(&shape(&mut a, LATIN, Some(120.0)).metrics());
    assert!(
        reference.2 > 1,
        "the reference paragraph wraps: {reference:?}"
    );

    let barrier = Barrier::new(2);
    thread::scope(|scope| {
        let workers: Vec<_> = [a, b]
            .into_iter()
            .map(|mut context| {
                let barrier = &barrier;
                scope.spawn(move || {
                    barrier.wait();
                    for _ in 0..SHAPES {
                        let metrics = shape(&mut context, LATIN, Some(120.0)).metrics();
                        assert_eq!(key(&metrics), reference);
                    }
                })
            })
            .collect();
        for worker in workers {
            worker.join().expect("a shaping thread panicked");
        }
    });
}

/// A face registered on the collection after two contexts were built shapes
/// in both. The probe face maps only the space and `A`, each one em wide, so
/// four `A`s in it are exactly four em; Roboto, the fallback a context that
/// never saw the face shapes with, draws a narrower `A`.
pub(crate) fn a_face_registered_after_the_fork_shapes_in_every_ui_runtime() {
    const SIZE: f32 = 20.0;
    let fonts = FontCollection::new();
    let mut a = TextContext::new(&fonts);
    let mut b = TextContext::new(&fonts);
    let style = TextStyle::new()
        .with_font_family("FLUI Probe Mono")
        .with_font_weight(FontWeight::W100)
        .with_font_size(f64::from(SIZE));
    let spans = vec![("AAAA".into(), Some(style))];
    let width = |context: &mut TextContext| {
        context
            .shape(&ParagraphSpec::new(&spans, SIZE, TextDirection::Ltr))
            .expect("valid fixture shapes")
            .metrics()
            .width
    };

    let before = width(&mut b);
    fonts
        .register_font(PROBE_MONO)
        .expect("the probe face loads");
    for (name, context) in [("a", &mut a), ("b", &mut b)] {
        let after = width(context);
        assert!(
            (after - f64::from(4.0 * SIZE)).abs() < 0.01,
            "ui_runtime {name}: four one-em `A`s are {} px wide, got {after}",
            4.0 * SIZE
        );
    }
    assert!(
        (before - f64::from(4.0 * SIZE)).abs() > 1.0,
        "before registration the probe family falls back to Roboto, got {before}"
    );
}

/// A clone is the same collection and a new one is not; every clone and
/// every context built from it counts as a holder until it drops; bytes with
/// no face are refused.
pub(crate) fn collection_handles_are_shared_and_counted() {
    let fonts = FontCollection::new();
    assert!(FontCollection::ptr_eq(&fonts, &fonts.clone()));
    assert!(!FontCollection::ptr_eq(&fonts, &FontCollection::new()));

    assert_eq!(font_collection_holders(&fonts), 1);
    let context = TextContext::new(&fonts);
    assert!(FontCollection::ptr_eq(context.fonts(), &fonts));
    assert_eq!(font_collection_holders(&fonts), 2);
    drop(context);
    assert_eq!(font_collection_holders(&fonts), 1);

    assert!(fonts.register_font(b"not a font").is_err());
    assert!(fonts.register_font(&[]).is_err());
}

/// `ShapedParagraph::runs_between` gives a stretch of the runs in their order, none left out of
/// which has a glyph that can ink between the rows asked for: each glyph is taken to reach as far
/// as its own paragraph of one line does. It gives few beside them, all of them for every row, and
/// none beside the ink.
pub(crate) fn runs_between_rows_are_the_ones_that_ink_there() {
    let fonts = FontCollection::new();
    fonts
        .register_font(include_bytes!("../assets/fonts/Roboto-Regular.ttf"))
        .expect("the fixture font loads");
    let mut context = TextContext::new(&fonts);
    let mut shaped = |text: &[(&str, f64)]| {
        let spans = text
            .iter()
            .map(|&(text, size)| (text.into(), Some(TextStyle::new().with_font_size(size))))
            .collect::<Vec<_>>();
        let mut paragraph = spec(&spans, None);
        let style = TextStyle::new().with_font_family("Roboto");
        paragraph.default_style = Some(&style);
        let layout = context.shape(&paragraph).expect("the text is set");
        layout.to_shaped()
    };
    // How far a glyph set at a size reaches from its baseline, up and down.
    let mut reach = |size: f64| {
        let line = shaped(&[("Ag", size)]);
        let ink = line.ink_bounds().expect("Roboto has bounds");
        let baseline = f64::from(line.runs().next().expect("a run").baseline());
        (baseline - ink.min_y(), ink.max_y() - baseline)
    };
    let (small, tall) = (reach(10.0), reach(80.0));
    let lines = "Agile\n".repeat(20);
    let paragraph = shaped(&[(&lines, 10.0), ("Ag\n", 80.0), (&lines, 10.0)]);
    let runs = paragraph.runs().collect::<Vec<_>>();
    assert!(runs.len() >= 41, "a run a line, {}", runs.len());

    let ink = paragraph.ink_bounds().expect("Roboto has bounds");
    let mut top = ink.min_y() - 20.0;
    while top < ink.max_y() + 20.0 {
        let bottom = top + 15.0;
        let given = paragraph.runs_between(top, bottom);
        let given = given.map(|run| run.baseline()).collect::<Vec<_>>();
        let inks = |size: f32, baseline: f32| {
            let (above, below) = if size > 10.0 { tall } else { small };
            let baseline = f64::from(baseline);
            baseline - above <= bottom && baseline + below >= top
        };
        for run in runs
            .iter()
            .filter(|run| inks(run.font_size(), run.baseline()))
        {
            assert!(
                given.contains(&run.baseline()),
                "the run on {} inks between {top} and {bottom}",
                run.baseline()
            );
        }
        // As many as stand within the reach of the tallest run.
        assert!(
            given.len() < 20,
            "{} between {top} and {bottom}",
            given.len()
        );
        top += 1.0;
    }
    let all = paragraph.runs_between(f64::NEG_INFINITY, f64::INFINITY);
    assert_eq!(all.len(), runs.len());
    assert_eq!(paragraph.runs_between(ink.max_y() + 90.0, 1e9).len(), 0);
    assert_eq!(paragraph.runs_between(-1e9, ink.min_y() - 90.0).len(), 0);
    assert_eq!(paragraph.largest_font_size(), 80.0);
}
