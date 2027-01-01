//! Layout tests for the [`Wrap`] widget mounted in a window: run-building, wrapping and
//! alignment in each reading and vertical direction. A wrap's children here are 40×40
//! `SizedBox`es, each a `RenderConstrainedBox` told apart from the fixture's by its size.

use flui_foundation::geometry::{Offset, Size};
use flui_objects::{RenderConstrainedBox, RenderWrap};
use flui_rendering::layout::Mounted;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::Tester;
use flui_view::{IntoView, ViewExt};
use flui_widgets::{SizedBox, Wrap};

/// The size of every child of the wraps here.
const BOX: Size = Size::new(40.0, 40.0);

/// `view` mounted under loose constraints of `side × side`.
fn mount_loose(side: f64, view: impl IntoView) -> Tester {
    Tester::mount(Constrain::loose(Size::new(side, side)).child(view))
}

/// The wrap's size and the offsets of its children in it, in the order it holds them.
fn wrap_layout(t: &mut Tester) -> (Size, Vec<Offset>) {
    let mut frame = t.frame();
    let wrap = frame
        .only::<Mounted<RenderWrap>>()
        .expect("the view forms one wrap")
        .size
        .expect("the wrap is laid out");
    let children: Vec<Offset> = frame
        .render_all::<Mounted<RenderConstrainedBox>>()
        .into_iter()
        .filter(|geometry| geometry.size == Some(BOX))
        .map(|geometry| geometry.offset)
        .collect();
    (wrap, children)
}

/// Three of the wraps' boxes.
fn three_boxes() -> Wrap {
    Wrap::new(vec![
        SizedBox::new(40.0, 40.0).boxed(),
        SizedBox::new(40.0, 40.0).boxed(),
        SizedBox::new(40.0, 40.0).boxed(),
    ])
}

// ── Run wrapping ──────────────────────────────────────────────────────────────

#[test]
pub(crate) fn wrap_three_boxes_form_two_runs_when_width_is_narrow() {
    // Three 40×40 boxes in a max-100-wide loose constraint.
    // Run 1: box[0] at (0,0), box[1] at (40,0) — both fit (80 ≤ 100).
    // Run 2: box[2] wraps to (0,40).
    //
    // Without wrapping, box[2] would land at (80, 0) and this assertion fails.
    let mut t = mount_loose(100.0, three_boxes());

    let (size, offsets) = wrap_layout(&mut t);
    assert_eq!(size, Size::new(80.0, 80.0));
    assert_eq!(
        offsets,
        [
            Offset::new(0.0, 0.0),
            Offset::new(40.0, 0.0),
            Offset::new(0.0, 40.0),
        ],
        "third child must wrap to a second row, not overflow the first run",
    );
    t.finish();
}

// ── Reading direction ─────────────────────────────────────────────────────────

/// Each axis follows its own direction: the reading direction flips the
/// horizontal axis and `vertical_direction` the vertical one, whichever of
/// them is a wrap's main axis. Every row after the first replaces the root
/// with the same wrap, so a change of either direction alone lays it out again.
#[test]
pub(crate) fn wrap_axes_follow_the_reading_and_vertical_directions() {
    use flui_foundation::TextDirection;
    use flui_foundation::geometry::Axis;
    use flui_objects::VerticalDirection;
    use flui_widgets::Directionality;

    // Three 40×40 boxes in a 100-wide (or 100-tall) space: two in the first
    // run, one in the second, in an 80×80 wrap.
    let view = |axis, text, vertical| {
        Constrain::loose(Size::new(100.0, 100.0)).child(Directionality::new(
            text,
            three_boxes().direction(axis).vertical_direction(vertical),
        ))
    };
    use Axis::{Horizontal, Vertical};
    use TextDirection::{Ltr, Rtl};
    use VerticalDirection::{Down, Up};
    let rows = [
        (Horizontal, Ltr, Up, [(0.0, 40.0), (40.0, 40.0), (0.0, 0.0)]),
        (
            Horizontal,
            Ltr,
            Down,
            [(0.0, 0.0), (40.0, 0.0), (0.0, 40.0)],
        ),
        (
            Horizontal,
            Rtl,
            Up,
            [(40.0, 40.0), (0.0, 40.0), (40.0, 0.0)],
        ),
        (Vertical, Rtl, Down, [(40.0, 0.0), (40.0, 40.0), (0.0, 0.0)]),
        (Vertical, Ltr, Down, [(0.0, 0.0), (0.0, 40.0), (40.0, 0.0)]),
        (Vertical, Ltr, Up, [(0.0, 40.0), (0.0, 0.0), (40.0, 40.0)]),
        (Vertical, Rtl, Up, [(40.0, 40.0), (40.0, 0.0), (0.0, 40.0)]),
    ];
    let (axis, text, vertical, _) = rows[0];
    let mut t = Tester::mount(view(axis, text, vertical));
    for (index, (axis, text, vertical, expected)) in rows.into_iter().enumerate() {
        if index > 0 {
            t.replace_root(view(axis, text, vertical));
        }
        let (size, offsets) = wrap_layout(&mut t);
        let expected: Vec<Offset> = expected.iter().map(|&(x, y)| Offset::new(x, y)).collect();
        assert_eq!(offsets, expected, "{axis:?} wrap, {text:?}, {vertical:?}");
        assert_eq!(
            size,
            Size::new(80.0, 80.0),
            "{axis:?} wrap, {text:?}, {vertical:?}"
        );
    }
    t.finish();
}

/// In a right-to-left subtree `Start` and `End` name the reading edges, and a
/// lone child under `SpaceBetween` sits at the start, as it does left to right.
#[test]
pub(crate) fn wrap_alignment_names_the_reading_edges() {
    use flui_foundation::TextDirection;
    use flui_objects::WrapAlignment;
    use flui_widgets::Directionality;

    for (text, alignment, x) in [
        (TextDirection::Rtl, WrapAlignment::Start, 60.0),
        (TextDirection::Rtl, WrapAlignment::End, 0.0),
        (TextDirection::Rtl, WrapAlignment::Center, 30.0),
        (TextDirection::Rtl, WrapAlignment::SpaceBetween, 60.0),
        (TextDirection::Ltr, WrapAlignment::SpaceBetween, 0.0),
        (TextDirection::Ltr, WrapAlignment::End, 60.0),
    ] {
        let mut t = Tester::mount(Constrain::tight(Size::new(100.0, 100.0)).child(
            Directionality::new(
                text,
                Wrap::new(vec![SizedBox::new(40.0, 40.0).boxed()]).alignment(alignment),
            ),
        ));
        let (_, offsets) = wrap_layout(&mut t);
        assert_eq!(offsets, [Offset::new(x, 0.0)], "{text:?}, {alignment:?}");
        t.finish();
    }
}

/// A wrap in a right-to-left subtree starts each run at the right, and
/// follows the ambient direction when it changes.
///
/// Red-check: never hand the render object the ambient direction (every
/// run starts at the left).
/// ```diff
/// src/wrap/overflow_indicator.rs
/// -            .with_text_direction(Directionality::of_render_object(ctx))
/// +            .with_text_direction(flui_foundation::TextDirection::Ltr)
/// ```
#[test]
pub(crate) fn wrap_starts_its_runs_at_the_reading_edge() {
    use flui_foundation::TextDirection;
    use flui_widgets::Directionality;

    let view = |direction| {
        Constrain::loose(Size::new(100.0, 100.0))
            .child(Directionality::new(direction, three_boxes()))
    };
    let mut t = Tester::mount(view(TextDirection::Rtl));
    assert_eq!(
        wrap_layout(&mut t).1,
        [
            Offset::new(40.0, 0.0),
            Offset::new(0.0, 0.0),
            Offset::new(40.0, 40.0),
        ],
        "right to left: each run starts at the right"
    );
    t.replace_root(view(TextDirection::Ltr));
    assert_eq!(
        wrap_layout(&mut t).1,
        [
            Offset::new(0.0, 0.0),
            Offset::new(40.0, 0.0),
            Offset::new(0.0, 40.0),
        ],
        "a change of direction lays the wrap out again"
    );
    t.finish();
}

/// Each option of `Wrap` reaches the `RenderWrap`. Children of 40×40, 40×20 and
/// 40×40 in a 100×100 wrap form two runs 40 deep: the first two children, then the
/// third at y 40. Each row sets one option and the children move as its rule says
/// (the rules are the `wrap_*` tables of `flui-objects`' render-object harness).
#[test]
pub(crate) fn wrap_options_reach_the_render_wrap() {
    use flui_objects::{WrapAlignment, WrapCrossAlignment};

    let wrap = || {
        Wrap::new(vec![
            SizedBox::new(40.0, 40.0).boxed(),
            SizedBox::new(40.0, 20.0).boxed(),
            SizedBox::new(40.0, 40.0).boxed(),
        ])
    };
    /// A case: its name, the wrap, and each child's expected (x, y).
    type Case = (&'static str, Wrap, [(f64, f64); 3]);
    let rows: Vec<Case> = vec![
        // each run's free space leads: 100 − 80 and 100 − 40
        (
            "alignment end",
            wrap().alignment(WrapAlignment::End),
            [(20.0, 0.0), (60.0, 0.0), (60.0, 40.0)],
        ),
        // 40 + 10 + 40 still fits the first run
        (
            "spacing",
            wrap().spacing(10.0),
            [(0.0, 0.0), (50.0, 0.0), (0.0, 40.0)],
        ),
        // the runs' free space, 100 − 80, leads
        (
            "run alignment end",
            wrap().run_alignment(WrapAlignment::End),
            [(0.0, 20.0), (40.0, 20.0), (0.0, 60.0)],
        ),
        (
            "run spacing",
            wrap().run_spacing(10.0),
            [(0.0, 0.0), (40.0, 0.0), (0.0, 50.0)],
        ),
        // the 20-tall child sits at its run's bottom, 40 − 20
        (
            "cross axis alignment end",
            wrap().cross_axis_alignment(WrapCrossAlignment::End),
            [(0.0, 0.0), (40.0, 20.0), (0.0, 40.0)],
        ),
    ];
    let mut failures = Vec::new();
    for (case, wrap, expected) in rows {
        let mut t = Tester::mount(Constrain::tight(Size::new(100.0, 100.0)).child(wrap));
        let actual: Vec<Offset> = crate::common::boxes_under_fixture(&mut t)
            .into_iter()
            .map(|child| child.offset)
            .collect();
        let expected: Vec<Offset> = expected.iter().map(|&(x, y)| Offset::new(x, y)).collect();
        if actual != expected {
            failures.push(format!("{case}: {actual:?}, expected {expected:?}"));
        }
        t.finish();
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
