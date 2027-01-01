//! Flex parent-data parity — the first coverage of the `ParentDataView` seam.
//!
//! `Expanded`/`Flexible` contribute a `FlexParentData` (flex factor + fit) to
//! their child's render node, which the parent `RenderFlex` reads to allocate
//! the main axis. This proves the seam end-to-end: the configured flex reaches
//! the render tree and drives both child **sizes** and **offsets**.

use crate::common::boxes_under_fixture;
use flui_foundation::geometry::{Offset, Size};
use flui_objects::{CrossAxisAlignment, RenderFlex, VerticalDirection};
use flui_rendering::layout::Mounted;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::Tester;
use flui_view::IntoView;
use flui_widgets::{Column, Expanded, Row, SizedBox};

/// `view` laid out at exactly 100 × 100.
fn in_square(view: impl IntoView) -> Constrain {
    Constrain::tight(Size::new(100.0, 100.0)).child(view)
}

/// The offsets of the flex's children, in the order it holds them.
fn child_offsets(t: &mut Tester) -> Vec<Offset> {
    boxes_under_fixture(t)
        .into_iter()
        .map(|child| child.offset)
        .collect()
}

#[test]
pub(crate) fn vertical_direction_updates_mounted_flex_children() {
    for vertical in [false, true] {
        let content = |direction| {
            let children = vec![SizedBox::new(20.0, 10.0), SizedBox::new(30.0, 20.0)];
            in_square(
                flui_widgets::Flex::new(
                    if vertical {
                        flui_objects::FlexDirection::Vertical
                    } else {
                        flui_objects::FlexDirection::Horizontal
                    },
                    children,
                )
                .cross_axis_alignment(CrossAxisAlignment::Start)
                .vertical_direction(direction),
            )
        };
        let mut t = Tester::mount(content(VerticalDirection::Down));
        let flex = t
            .frame()
            .only::<Mounted<RenderFlex>>()
            .expect("one flex")
            .render;
        let children: Vec<_> = boxes_under_fixture(&mut t)
            .into_iter()
            .map(|child| child.render)
            .collect();
        for direction in [VerticalDirection::Up, VerticalDirection::Down] {
            t.replace_root(content(direction));
            assert_eq!(
                t.frame()
                    .only::<Mounted<RenderFlex>>()
                    .expect("one flex")
                    .render,
                flex,
                "a change of direction keeps the flex"
            );
            let laid = boxes_under_fixture(&mut t);
            assert_eq!(
                laid.iter().map(|child| child.render).collect::<Vec<_>>(),
                children,
                "a change of direction keeps the children"
            );
            let up = direction == VerticalDirection::Up;
            let second = if vertical {
                Offset::new(0.0, if up { 70.0 } else { 10.0 })
            } else {
                Offset::new(20.0, if up { 80.0 } else { 0.0 })
            };
            assert_eq!(
                child_offsets(&mut t),
                [Offset::new(0.0, if up { 90.0 } else { 0.0 }), second],
                "vertical: {vertical}, {direction:?}"
            );
        }
        t.finish();
    }
    // The convenience producers share the same configuration path.
    let mut row = Tester::mount(in_square(
        Row::new((SizedBox::new(20.0, 10.0),))
            .cross_axis_alignment(CrossAxisAlignment::Start)
            .vertical_direction(VerticalDirection::Up),
    ));
    assert_eq!(child_offsets(&mut row), [Offset::new(0.0, 90.0)]);
    row.finish();
    let mut column = Tester::mount(in_square(
        Column::new((SizedBox::new(20.0, 10.0),)).vertical_direction(VerticalDirection::Up),
    ));
    let [child] = child_offsets(&mut column)[..] else {
        panic!("the column holds one child");
    };
    assert_eq!(child.dy, 90.0);
    column.finish();
}

#[test]
pub(crate) fn two_expandeds_split_main_axis_by_flex_factor() {
    // Two Expandeds at flex 1 and 2 split a 300-wide row 100 / 200.
    let mut t = Tester::mount(Constrain::tight(Size::new(300.0, 50.0)).child(Row::new((
        Expanded::new(SizedBox::height(50.0)),
        Expanded::new(SizedBox::height(50.0)).flex(2),
    ))));

    let children: Vec<(Option<Size>, Offset)> = boxes_under_fixture(&mut t)
        .into_iter()
        .map(|child| (child.size, child.offset))
        .collect();
    assert_eq!(
        children,
        [
            (Some(Size::new(100.0, 50.0)), Offset::new(0.0, 0.0)),
            (Some(Size::new(200.0, 50.0)), Offset::new(100.0, 0.0)),
        ]
    );
    t.finish();
}

/// Each option of `Row` and `Flexible` reaches the `RenderFlex`: two 20×10 and 30×20
/// children in a 200×100 row move or resize as that option's rule says (the rules are
/// the `flex_*` tables of `flui-objects`' render-object harness).
#[test]
pub(crate) fn flex_options_reach_the_render_flex() {
    use flui_foundation::TextDirection;
    use flui_objects::{MainAxisAlignment, MainAxisSize};
    use flui_rendering::parent_data::FlexFit;
    use flui_widgets::{Directionality, Flexible};

    let row = || {
        Row::new((SizedBox::new(20.0, 10.0), SizedBox::new(30.0, 20.0)))
            .cross_axis_alignment(CrossAxisAlignment::Start)
    };
    fn in_row(view: impl IntoView) -> Constrain {
        Constrain::tight(Size::new(200.0, 100.0)).child(view)
    }
    let placed = |x, y, width, height| (Some(Size::new(width, height)), Offset::new(x, y));
    /// A case: its name, the mounted row, and each child's expected size and offset.
    type Case = (&'static str, Constrain, [(Option<Size>, Offset); 2]);
    let rows: Vec<Case> = vec![
        // free 200 − 50 = 150 leads
        (
            "main axis end",
            in_row(row().main_axis_alignment(MainAxisAlignment::End)),
            [
                placed(150.0, 0.0, 20.0, 10.0),
                placed(170.0, 0.0, 30.0, 20.0),
            ],
        ),
        (
            "main axis space between",
            in_row(row().main_axis_alignment(MainAxisAlignment::SpaceBetween)),
            [placed(0.0, 0.0, 20.0, 10.0), placed(170.0, 0.0, 30.0, 20.0)],
        ),
        // 100 − height
        (
            "cross axis end",
            in_row(row().cross_axis_alignment(CrossAxisAlignment::End)),
            [
                placed(0.0, 90.0, 20.0, 10.0),
                placed(20.0, 80.0, 30.0, 20.0),
            ],
        ),
        (
            "cross axis stretch",
            in_row(row().cross_axis_alignment(CrossAxisAlignment::Stretch)),
            [
                placed(0.0, 0.0, 20.0, 100.0),
                placed(20.0, 0.0, 30.0, 100.0),
            ],
        ),
        (
            "spacing",
            in_row(row().spacing(10.0)),
            [placed(0.0, 0.0, 20.0, 10.0), placed(30.0, 0.0, 30.0, 20.0)],
        ),
        // a min-sized row under loose constraints is 50 wide, so end leads with nothing
        (
            "main axis size min",
            Constrain::loose(Size::new(200.0, 100.0)).child(
                row()
                    .main_axis_size(MainAxisSize::Min)
                    .main_axis_alignment(MainAxisAlignment::End),
            ),
            [placed(0.0, 0.0, 20.0, 10.0), placed(20.0, 0.0, 30.0, 20.0)],
        ),
        // right to left: the first child takes the rightmost 20
        (
            "rtl",
            in_row(Directionality::new(TextDirection::Rtl, row())),
            [
                placed(180.0, 0.0, 20.0, 10.0),
                placed(150.0, 0.0, 30.0, 20.0),
            ],
        ),
        // shares 200·1/4 and 200·3/4; the loose child keeps 20, the tight one fills 150
        (
            "flexible flex and fit",
            in_row(
                Row::new((
                    Flexible::new(SizedBox::new(20.0, 10.0)).flex(1),
                    Flexible::new(SizedBox::new(30.0, 20.0))
                        .flex(3)
                        .fit(FlexFit::Tight),
                ))
                .cross_axis_alignment(CrossAxisAlignment::Start),
            ),
            [placed(0.0, 0.0, 20.0, 10.0), placed(20.0, 0.0, 150.0, 20.0)],
        ),
    ];
    let mut failures = Vec::new();
    for (case, fixture, expected) in rows {
        let mut t = Tester::mount(fixture);
        let actual: Vec<(Option<Size>, Offset)> = boxes_under_fixture(&mut t)
            .into_iter()
            .map(|child| (child.size, child.offset))
            .collect();
        if actual != expected {
            failures.push(format!("{case}: {actual:?}, expected {expected:?}"));
        }
        t.finish();
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// A NaN or infinite spacing lays out as no spacing, on the first build and on
/// a rebuild alike, rather than leaving the children after the first at a NaN
/// offset and a flexible child at zero.
#[test]
pub(crate) fn an_unusable_flex_spacing_lays_out_as_none() {
    let content = |spacing: f64| {
        in_square(
            Row::new((
                SizedBox::new(20.0, 10.0),
                Expanded::new(SizedBox::new(0.0, 10.0)),
                SizedBox::new(30.0, 10.0),
            ))
            .spacing(spacing)
            .cross_axis_alignment(CrossAxisAlignment::Start),
        )
    };
    let unspaced = [
        Offset::new(0.0, 0.0),
        Offset::new(20.0, 0.0),
        Offset::new(70.0, 0.0),
    ];
    for spacing in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mut t = Tester::mount(content(spacing));
        assert_eq!(
            child_offsets(&mut t),
            unspaced,
            "mounted with spacing {spacing}"
        );
        t.replace_root(content(10.0));
        assert_eq!(
            child_offsets(&mut t),
            [
                Offset::new(0.0, 0.0),
                Offset::new(30.0, 0.0),
                Offset::new(70.0, 0.0)
            ],
            "rebuilt to 10 from {spacing}"
        );
        t.replace_root(content(spacing));
        assert_eq!(
            child_offsets(&mut t),
            unspaced,
            "rebuilt to spacing {spacing}"
        );
        t.finish();
    }
}
