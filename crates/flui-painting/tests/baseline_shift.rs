//! Text off the baseline of its line (ADR-0580): superscripts, subscripts and shifts by hand.

use flui_foundation::TextDirection;
use flui_foundation::geometry::Lerp;
use flui_painting::parley_text::{InlineBoxSpec, ParagraphLayout, ParagraphSpec};
use flui_painting::typography::{BaselineShift, FontWeight, SharedText, TextOverflow, TextStyle};
use flui_painting::{FontCollection, TextContext, TextLayoutError};

const ROBOTO: &[u8] = include_bytes!("../assets/fonts/Roboto-Regular.ttf");

const SIZE: f32 = 16.0;

fn context_of(font: &'static [u8]) -> TextContext {
    let fonts = FontCollection::new();
    fonts.register_font(font).expect("the fixture font loads");
    TextContext::new(&fonts)
}

fn roboto() -> TextStyle {
    TextStyle::new().with_font_family("Roboto")
}

type Spans<'a> = &'a [(&'a str, Option<BaselineShift>)];

fn lay_out(
    spans: Spans<'_>,
    settle: impl Fn(ParagraphSpec<'_>) -> ParagraphSpec<'_>,
) -> Result<ParagraphLayout, TextLayoutError> {
    let spans = spans
        .iter()
        .map(|&(text, shift)| {
            (
                SharedText::from(text),
                Some(roboto().with_baseline_shift(shift)),
            )
        })
        .collect::<Vec<_>>();
    context_of(ROBOTO).shape(&settle(ParagraphSpec::new(
        &spans,
        SIZE,
        TextDirection::Ltr,
    )))
}

/// The size and the baseline of each run, in the order they are painted.
fn runs(layout: &ParagraphLayout) -> Vec<(f32, f32)> {
    let shaped = layout.to_shaped();
    let runs = shaped.runs().map(|run| (run.font_size(), run.baseline()));
    runs.collect::<Vec<_>>()
}

/// Roboto says of its superscripts and its subscripts how large they are and how far off, in its
/// 2048 units, and it is asked. What stands beside them keeps its place, whichever comes first.
#[test]
pub(crate) fn a_script_stands_where_its_font_says() {
    use BaselineShift::{Em, Subscript, Superscript};
    let em = |units: f32| units / 2048.0 * SIZE;
    let plain = runs(&lay_out(&[("x", None)], |spec| spec).expect("it shapes"));
    let [(size, line)] = plain[..] else {
        panic!("one run: {plain:?}")
    };
    let raised = (em(1331.0), line - em(977.0));
    let lowered = (em(1331.0), line + em(287.0));
    for (spans, expected) in [
        (
            &[("x", None), ("2", Some(Superscript)), (" y", None)][..],
            &[(size, line), raised, (size, line)][..],
        ),
        (
            &[("H", None), ("2", Some(Subscript)), ("O", None)],
            &[(size, line), lowered, (size, line)],
        ),
        (
            &[("2", Some(Superscript)), ("x", None)],
            &[raised, (size, line)],
        ),
        (&[("2", Some(Superscript))], &[raised]),
        (
            &[("a", Some(Em(0.25))), ("b", Some(Em(-0.25)))],
            &[(size, line - 4.0), (size, line + 4.0)],
        ),
        (&[("a", Some(Em(0.0)))], &[(size, line)]),
    ] {
        let found = runs(&lay_out(spans, |spec| spec).expect("it shapes"));
        assert_eq!(found.len(), expected.len(), "{spans:?}: {found:?}");
        for (found, expected) in found.iter().zip(expected) {
            let off = (found.0 - expected.0)
                .abs()
                .max((found.1 - expected.1).abs());
            assert!(off < 0.01, "{spans:?}: {found:?}, not {expected:?}");
        }
    }
    // A whole em is a shift as any other: only one of nothing is none.
    let raised = lay_out(&[("x", None), ("a", Some(Em(1.0)))], |spec| spec);
    let raised = runs(&raised.expect("it shapes"));
    let [(_, line), (_, up)] = raised[..] else {
        panic!("two runs: {raised:?}")
    };
    assert!((line - up - SIZE).abs() < 0.01, "{raised:?}");
}

/// `font` with the size and the offset its `OS/2` table gives `script` set.
fn with_script(font: &[u8], script: BaselineShift, size: i16, offset: i16) -> &'static [u8] {
    let mut font = font.to_vec();
    let records = usize::from(u16::from_be_bytes([font[4], font[5]]));
    let record = (0..records)
        .map(|at| 12 + at * 16)
        .find(|&at| &font[at..at + 4] == b"OS/2")
        .expect("Roboto has the table");
    let place = <[u8; 4]>::try_from(&font[record + 8..record + 12]).expect("four bytes");
    let table = usize::try_from(u32::from_be_bytes(place)).expect("it is in the file");
    // `ySubscriptYSize` and `ySuperscriptYSize`, each two fields before its offset.
    let at = table
        + if script == BaselineShift::Subscript {
            12
        } else {
            20
        };
    font[at..at + 2].copy_from_slice(&size.to_be_bytes());
    font[at + 4..at + 6].copy_from_slice(&offset.to_be_bytes());
    font.leak()
}

/// A font that leaves the fields empty, or gives what is no script, has its scripts drawn two
/// thirds as large, a superscript raised by a third and a subscript lowered by a fifth.
#[test]
pub(crate) fn a_font_that_says_no_script_is_not_asked() {
    use BaselineShift::{Subscript, Superscript};
    for (shift, up, unsaid) in [(Superscript, 1.0, 1.0 / 3.0), (Subscript, -1.0, 1.0 / 5.0)] {
        let (thirds, asked) = ((2.0 / 3.0, unsaid), (0.5, 0.25));
        let low = if shift == Subscript {
            thirds
        } else {
            (0.5, 0.5)
        };
        for (size, offset, expected) in [
            (1024, 512, asked),
            (0, 0, thirds),
            (1024, 0, thirds),
            (2048, 512, thirds),
            (-1024, 512, thirds),
            (1024, 4096, thirds),
            // A subscript as low makes its line grow.
            (1024, 1024, low),
            // The other way: a subscript's offset written as a coordinate.
            (1024, -512, thirds),
        ] {
            let font = with_script(ROBOTO, shift, size, offset);
            let spans = [
                (SharedText::from("x"), Some(roboto())),
                (
                    SharedText::from("2"),
                    // The family is the paragraph's.
                    Some(TextStyle::new().with_baseline_shift(shift)),
                ),
            ];
            let root = roboto();
            let spec = ParagraphSpec::new(&spans, SIZE, TextDirection::Ltr).default_style(&root);
            let layout = context_of(font).shape(&spec).expect("it shapes");
            let found = runs(&layout);
            let [(_, line), (drawn, stands)] = found[..] else {
                panic!("two runs: {found:?}")
            };
            let shares = (drawn / SIZE, (line - stands) / SIZE * up);
            let off = (shares.0 - expected.0)
                .abs()
                .max((shares.1 - expected.1).abs());
            assert!(
                off < 0.001,
                "{shift:?}, {size}, {offset}: {shares:?}, not {expected:?}"
            );
        }
    }
}

/// A shift by hand moves with a style that is animated, and a script switches half way.
#[test]
pub(crate) fn a_shift_by_hand_is_interpolated() {
    use BaselineShift::{Em, Superscript};
    for (from, to, t, expected) in [
        (Some(Em(0.0)), Some(Em(0.5)), 0.25, Some(Em(0.125))),
        (Some(Em(0.0)), Some(Superscript), 0.25, Some(Em(0.0))),
        (Some(Em(0.0)), Some(Superscript), 0.5, Some(Superscript)),
        (None, Some(Em(0.5)), 0.25, None),
    ] {
        let [from, to] = [from, to].map(|shift| TextStyle::new().with_baseline_shift(shift));
        assert_eq!(
            from.lerp_to(&to, t).baseline_shift(),
            expected,
            "{from:?}, {t}"
        );
    }
}

/// A line is as high with a script as without one, where it is broken, cut and measured too, and
/// its baseline is where it was.
#[test]
pub(crate) fn a_script_does_not_move_the_lines() {
    use BaselineShift::{Subscript, Superscript};
    // At the start of the text, lower than its line.
    static BOX: [InlineBoxSpec; 1] = [InlineBoxSpec::new(0, 5.0, 5.0)];
    let text = |shift, has_a_box: bool| {
        [
            (if has_a_box { "\u{FFFC}" } else { "" }, None),
            ("A claim", None),
            ("7", shift),
            (" that needs a note, and one more", None),
            ("12", shift),
            (" that needs another", None),
        ]
    };
    for (name, max_lines, height, has_a_box) in [
        ("wrapped", None, None, false),
        ("beside a box", None, None, true),
        ("cut", Some(2), None, false),
        ("cut on the line of a script", Some(1), None, false),
        ("cut there beside a box", Some(1), None, true),
        ("under an explicit height", None, Some(30.0), false),
    ] {
        let lay_out = |shift| {
            let layout = lay_out(&text(shift, has_a_box), |spec| {
                let spec = spec.inline_boxes(&BOX[..usize::from(has_a_box)]);
                let spec = spec.max_width(110.0).max_lines(max_lines);
                spec.line_height(height).overflow(TextOverflow::Ellipsis)
            });
            layout.expect("it shapes").metrics()
        };
        let plain = lay_out(None);
        assert_eq!(plain.line_count > 1, max_lines != Some(1), "{name}");
        for shift in [Superscript, Subscript] {
            let metrics = lay_out(Some(shift));
            let per_line = |height: f64, lines: usize| height / lines as f64;
            assert!(
                (per_line(metrics.height, metrics.line_count)
                    - per_line(plain.height, plain.line_count))
                .abs()
                    < 0.001,
                "{name}, {shift:?}: {metrics:?}, not {plain:?}"
            );
            assert_eq!(
                metrics.alphabetic_baseline, plain.alphabetic_baseline,
                "{name}"
            );
        }
    }
}

/// A shift no layout can hold is refused where the text is laid out.
#[test]
pub(crate) fn a_shift_that_is_no_number_is_refused() {
    for shift in [f64::NAN, f64::INFINITY, 1e300] {
        let refused = lay_out(&[("x", Some(BaselineShift::Em(shift)))], |spec| spec);
        assert!(
            matches!(refused, Err(TextLayoutError::InvalidBaselineShift { .. })),
            "{shift}: {:?}",
            refused.map(|_| ())
        );
    }
    // The paragraph's shift is one of the size of the phrase that inherits it.
    let root = roboto().with_font_size(1.0);
    let root = root.with_baseline_shift(BaselineShift::Em(1e38));
    let spans = [(
        SharedText::from("x"),
        Some(TextStyle::new().with_font_size(10.0)),
    )];
    let spec = ParagraphSpec::new(&spans, SIZE, TextDirection::Ltr).default_style(&root);
    let refused = context_of(ROBOTO).shape(&spec).map(|_| ());
    assert!(
        matches!(refused, Err(TextLayoutError::InvalidBaselineShift { .. })),
        "{refused:?}"
    );
}

/// The paragraph's own style shifts what no span's does, the ellipsis that cuts it too, and a span
/// is put back on the baseline by a shift of nothing.
#[test]
pub(crate) fn a_paragraph_shifts_what_no_span_does() {
    let root = roboto().with_baseline_shift(BaselineShift::Superscript);
    let back = root.clone().with_baseline_shift(BaselineShift::Em(0.0));
    let spans = [
        (SharedText::from("on "), Some(back)),
        (SharedText::from("a note cut where the box ends"), None),
    ];
    let spec = ParagraphSpec::new(&spans, SIZE, TextDirection::Ltr)
        .default_style(&root)
        .max_width(90.0)
        .max_lines(1)
        .overflow(TextOverflow::Ellipsis);
    let layout = context_of(ROBOTO).shape(&spec).expect("it shapes");
    let found = runs(&layout);
    let [(size, line), note, ellipsis] = found[..] else {
        panic!("a word, a note and an ellipsis: {found:?}")
    };
    assert_eq!(size, SIZE);
    assert!(note.0 < size && note.1 < line, "{found:?}");
    assert_eq!(ellipsis, note);
}

/// The font asked is the paragraph's where the phrase names none. One that lists a fallback alone is
/// drawn in the font of a text of no family, and that one is asked.
#[test]
pub(crate) fn a_script_asks_the_font_it_is_drawn_in() {
    // It says nothing of scripts, where Roboto, which stands for a text of no family, does.
    const PROBE: &[u8] = include_bytes!("../assets/fonts/probe-mono-100.ttf");
    let root = TextStyle::new().with_font_family("FLUI Probe Mono");
    let script = TextStyle::new().with_baseline_shift(BaselineShift::Superscript);
    let listed = script
        .clone()
        .with_font_family_fallback(["FLUI Probe Mono"]);
    for (script, expected) in [(script, 2.0 / 3.0), (listed, 1331.0 / 2048.0)] {
        let spans = [(SharedText::from("A"), Some(script))];
        let spec = ParagraphSpec::new(&spans, SIZE, TextDirection::Ltr).default_style(&root);
        let layout = context_of(PROBE).shape(&spec).expect("it shapes");
        let found = runs(&layout);
        let [(size, _)] = found[..] else {
            panic!("one run: {found:?}")
        };
        let share = size / SIZE;
        assert!((share - expected).abs() < 0.001, "{share}, not {expected}");
    }
}

/// A phrase drawn in the heavier face of its family is placed by the numbers of that one.
#[test]
pub(crate) fn a_script_asks_the_face_of_its_weight() {
    const LIGHT: &[u8] = include_bytes!("../assets/fonts/probe-mono-100.ttf");
    const HEAVY: &[u8] = include_bytes!("../assets/fonts/probe-mono-600.ttf");
    let fonts = FontCollection::new();
    let heavy = with_script(HEAVY, BaselineShift::Superscript, 500, 250);
    for font in [LIGHT, heavy] {
        fonts.register_font(font).expect("the fixture font loads");
    }
    let script = |weight, adjustment| {
        let style = TextStyle::new()
            .with_font_family("FLUI Probe Mono")
            .with_baseline_shift(BaselineShift::Superscript);
        let spans = [(SharedText::from("A"), Some(style))];
        let root = TextStyle::new().with_font_weight(weight);
        let spec = ParagraphSpec::new(&spans, SIZE, TextDirection::Ltr).default_style(&root);
        let spec = spec.font_weight_adjustment(adjustment);
        let layout = TextContext::new(&fonts).shape(&spec).expect("it shapes");
        runs(&layout)[0].0 / SIZE
    };
    let (light, heavy) = (script(FontWeight::W100, 0), script(FontWeight::W600, 0));
    assert!((light - 2.0 / 3.0).abs() < 0.001, "{light}");
    assert!((heavy - light).abs() > 0.05, "{heavy}");
    // The weight a reader asks all text to have more of.
    assert_eq!(script(FontWeight::W100, 500), heavy);
}

/// A line that a shift by hand makes higher is as high where an ellipsis cuts it.
#[test]
pub(crate) fn a_cut_line_is_as_high_as_the_whole() {
    for shift in [1.5, -1.5] {
        let metrics = |max_width| {
            let spans = [
                ("on", None),
                ("the shelf above", Some(BaselineShift::Em(shift))),
            ];
            let layout = lay_out(&spans, |spec| {
                let spec = spec.max_width(max_width).max_lines(1);
                spec.overflow(TextOverflow::Ellipsis)
            });
            layout.expect("it shapes").metrics()
        };
        let (whole, cut) = (metrics(400.0), metrics(80.0));
        assert!(cut.width < whole.width && whole.height > 20.0, "{whole:?}");
        assert!(
            (cut.height - whole.height).abs() < 0.001,
            "{cut:?}, not {whole:?}"
        );
        let down = cut.alphabetic_baseline - whole.alphabetic_baseline;
        assert!(down.abs() < 0.001, "{cut:?}, not {whole:?}");
    }
}
