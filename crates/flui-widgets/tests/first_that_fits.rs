//! `FirstThatFits` mounted as an application mounts it: a `LayoutBuilder` in an alternative is
//! built for the one set of constraints it is laid out under, so the choice settles in the frame,
//! and the axes reach the layout. Its layout is pinned by the `harness_first_that_fits_*` rows of
//! `flui-objects`.

use std::cell::RefCell;
use std::rc::Rc;

use flui_foundation::geometry::Size;
use flui_objects::{FitAxes, RenderFirstThatFits};
use flui_rendering::constraints::BoxConstraints;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::Tester;
use flui_view::ViewExt;
use flui_widgets::{FirstThatFits, LayoutBuilder, SizedBox};

/// A `LayoutBuilder` that records the constraints of each build and builds a box of `size`.
fn recording_builder(builds: &Rc<RefCell<Vec<BoxConstraints>>>, size: Size) -> LayoutBuilder {
    let builds = Rc::clone(builds);
    LayoutBuilder::new(move |_ctx, constraints| {
        builds.borrow_mut().push(constraints);
        SizedBox::new(size.width, size.height)
    })
}

/// The size of the one first-that-fits layout in the window.
fn shown_size(tester: &mut Tester) -> Size {
    tester
        .frame()
        .only::<RenderFirstThatFits>()
        .expect("one first-that-fits layout")
        .size
        .expect("laid out")
}

/// Two builders, the first 250 wide and probed with the width lifted, the second 100 wide and
/// the last, in a window `width` wide and `height` tall at most. Each view of the test hands on
/// clones of the same two builders, so a builder builds again only when the constraints it is
/// laid out under change, as a builder an application keeps does. Each builds once for each set
/// of constraints, not once per layout pass. A frame that switches the choice builds nothing,
/// since the first is probed under the same constraints whatever the width and the second is not
/// laid out at all while the first is shown.
#[test]
fn a_layout_builder_in_an_alternative_builds_once_per_pass_and_settles() {
    let first = Rc::new(RefCell::new(Vec::new()));
    let last = Rc::new(RefCell::new(Vec::new()));
    let first_builder = recording_builder(&first, Size::new(250.0, 40.0));
    let last_builder = recording_builder(&last, Size::new(100.0, 40.0));
    let view = |width: f64, height: f64| {
        Constrain::loose(Size::new(width, height)).child(
            FirstThatFits::new(vec![
                first_builder.clone().boxed(),
                last_builder.clone().boxed(),
            ])
            .axes(FitAxes::Horizontal),
        )
    };

    // 200 wide: the first does not fit, the last is shown.
    let mut tester = Tester::mount(view(200.0, 100.0));
    assert_eq!(shown_size(&mut tester), Size::new(100.0, 40.0));
    assert_eq!(
        *first.borrow(),
        [BoxConstraints::new(0.0, f64::INFINITY, 0.0, 100.0)],
        "the probed builder sees the lifted width, once"
    );
    assert_eq!(
        *last.borrow(),
        [BoxConstraints::new(0.0, 200.0, 0.0, 100.0)],
        "the last builder sees the window's constraints, once"
    );
    tester.pump();
    assert_eq!(
        (first.borrow().len(), last.borrow().len()),
        (1, 1),
        "settled"
    );

    // 300 wide: the first fits and is shown; neither builder builds again.
    tester.replace_root(view(300.0, 100.0));
    assert_eq!(shown_size(&mut tester), Size::new(250.0, 40.0));
    assert_eq!((first.borrow().len(), last.borrow().len()), (1, 1));

    // 200 wide again: the last is laid out under the constraints it was built for.
    tester.replace_root(view(200.0, 100.0));
    assert_eq!(shown_size(&mut tester), Size::new(100.0, 40.0));
    assert_eq!((first.borrow().len(), last.borrow().len()), (1, 1));

    // Another height changes the constraints of both: each builds once more.
    tester.replace_root(view(200.0, 120.0));
    assert_eq!(shown_size(&mut tester), Size::new(100.0, 40.0));
    assert_eq!(
        first.borrow().last(),
        Some(&BoxConstraints::new(0.0, f64::INFINITY, 0.0, 120.0))
    );
    assert_eq!(
        last.borrow().last(),
        Some(&BoxConstraints::new(0.0, 200.0, 0.0, 120.0))
    );
    assert_eq!((first.borrow().len(), last.borrow().len()), (2, 2));
    tester.finish();
}

/// The axes reach the layout, at mount and on a rebuild: an alternative too tall for the window
/// fits on the width alone and not on both axes.
#[test]
fn a_first_that_fits_hands_its_axes_to_its_layout() {
    let view = |axes: FitAxes| {
        Constrain::loose(Size::new(200.0, 100.0)).child(
            FirstThatFits::new((SizedBox::new(80.0, 300.0), SizedBox::new(50.0, 20.0))).axes(axes),
        )
    };
    let mut tester = Tester::mount(view(FitAxes::Both));
    assert_eq!(shown_size(&mut tester), Size::new(50.0, 20.0), "both axes");
    tester.replace_root(view(FitAxes::Horizontal));
    assert_eq!(shown_size(&mut tester), Size::new(80.0, 100.0));
    tester.replace_root(view(FitAxes::Both));
    assert_eq!(shown_size(&mut tester), Size::new(50.0, 20.0));
    tester.finish();

    let mut tester = Tester::mount(Constrain::loose(Size::new(200.0, 100.0)).child(
        FirstThatFits::new((SizedBox::new(80.0, 300.0), SizedBox::new(50.0, 20.0))),
    ));
    assert_eq!(
        shown_size(&mut tester),
        Size::new(50.0, 20.0),
        "both by default"
    );
    tester.finish();
}
