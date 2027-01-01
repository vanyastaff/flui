//! Multi-level constraint propagation: each level's geometry would be wrong if a layer
//! mis-propagated constraints or mis-placed a child.

use crate::common::boxes_under_fixture;
use flui_foundation::geometry::{Offset, Size};
use flui_objects::RenderPadding;
use flui_rendering::layout::Mounted;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::Tester;
use flui_widgets::{Padding, SizedBox};

#[test]
pub(crate) fn nested_padding_accumulates_insets_through_levels() {
    // Padding(10) → Padding(5) → SizedBox(100): inner 110, outer 130.
    let mut t = Tester::mount(
        Constrain::loose(Size::new(1000.0, 1000.0))
            .child(Padding::all(10.0).child(Padding::all(5.0).child(SizedBox::square(100.0)))),
    );
    let paddings: Vec<(Option<Size>, Offset)> = t
        .frame()
        .render_all::<Mounted<RenderPadding>>()
        .into_iter()
        .map(|padding| (padding.size, padding.offset))
        .collect();
    assert_eq!(
        paddings,
        [
            (Some(Size::new(130.0, 130.0)), Offset::ZERO),
            // Inner padding sits at (10,10) inside the outer padding.
            (Some(Size::new(110.0, 110.0)), Offset::new(10.0, 10.0)),
        ],
        "outer padding, then inner"
    );
    let [inner_box] = boxes_under_fixture(&mut t)[..] else {
        panic!("the view forms one sized box");
    };
    assert_eq!(inner_box.size, Some(Size::new(100.0, 100.0)));
    assert_eq!(inner_box.offset, Offset::new(5.0, 5.0));
    t.finish();
}
