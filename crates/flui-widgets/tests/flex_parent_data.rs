//! Flex parent-data parity — the first coverage of the `ParentDataView` seam.
//!
//! `Expanded`/`Flexible` contribute a `FlexParentData` (flex factor + fit) to
//! their child's render node, which the parent `RenderFlex` reads to allocate
//! the main axis. This proves the seam end-to-end: the configured flex reaches
//! the render tree and drives both child **sizes** and **offsets**.

use crate::common::boxes_under_fixture;
use flui_foundation::geometry::{Offset, Size};
use flui_objects::{CrossAxisAlignment, RenderFlex, VerticalDirection};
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
        let flex = t.frame().only::<RenderFlex>().expect("one flex").render;
        let children: Vec<_> = boxes_under_fixture(&mut t)
            .into_iter()
            .map(|child| child.render)
            .collect();
        for direction in [VerticalDirection::Up, VerticalDirection::Down] {
            t.replace_root(content(direction));
            assert_eq!(
                t.frame().only::<RenderFlex>().expect("one flex").render,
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
