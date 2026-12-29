//! Rows of the sliver layout builder's render half and of the fractional
//! padding a page view centres its end pages with:
//! `RenderSliverLayoutBuilder`, which publishes the `SliverConstraints` it is
//! laid out with into a `SliverConstraintsCell` and takes its child's
//! geometry, and `RenderSliverFractionalPadding`, which pads its child at both
//! main-axis ends by a fraction of the viewport's main-axis extent. The rows
//! of what the builder shares with the other pass-through slivers (no child,
//! hits, a forwarded correction) are in `sliver_pass_through.rs`.

use std::rc::Rc;

use flui_foundation::geometry::{Axis, Size};
use flui_objects::{
    RenderColoredBox, RenderShrinkWrappingViewport, RenderSliverFractionalPadding,
    RenderSliverLayoutBuilder, RenderSliverToBoxAdapter, RenderViewport, SliverBuildInput,
    SliverConstraintsCell, SliverLayoutDimensions,
};
use flui_rendering::RenderUpdateImpact;
use flui_rendering::constraints::{AxisDirection, BoxConstraints, GrowthDirection};
use flui_rendering::testing::{Probe, RenderTester, TreeNode, box_node, sliver_node};
use flui_rendering::view::{ScrollDirection, ScrollPosition, ViewportOffset};

use super::scrolled;

const AXES: [AxisDirection; 4] = [
    AxisDirection::TopToBottom,
    AxisDirection::BottomToTop,
    AxisDirection::LeftToRight,
    AxisDirection::RightToLeft,
];

/// The viewport's extent along its axis, and across it.
const MAIN: f64 = 100.0;
const CROSS: f64 = 80.0;

/// A viewport's tight size for `main` along `axis` and `cross` across it.
fn viewport_size(axis: AxisDirection, main: f64, cross: f64) -> Size {
    if axis.axis() == Axis::Vertical {
        Size::new(cross, main)
    } else {
        Size::new(main, cross)
    }
}

/// A viewport along `axis` scrolled by `position`, around `sliver`.
fn viewport_at(axis: AxisDirection, position: ScrollPosition, sliver: TreeNode) -> TreeNode {
    let cross = if axis.axis() == Axis::Vertical {
        AxisDirection::LeftToRight
    } else {
        AxisDirection::TopToBottom
    };
    box_node(RenderViewport::with_offset(axis, cross, position))
        .label("viewport")
        .child(sliver)
}

/// A sliver of a box `extent` long along `axis` and as wide as the viewport
/// across it.
fn adapted_box(axis: AxisDirection, extent: f64) -> TreeNode {
    let size = viewport_size(axis, extent, 1_000.0);
    sliver_node(RenderSliverToBoxAdapter::new())
        .label("child")
        .child(box_node(RenderColoredBox::red(size.width, size.height)).label("content"))
}

/// A point `along` logical pixels from the viewport's leading edge on its axis,
/// in the middle of its cross axis, in root coordinates.
fn at_main_offset(axis: AxisDirection, viewport: Size, along: f64) -> (f64, f64) {
    match axis {
        AxisDirection::TopToBottom => (viewport.width / 2.0, along),
        AxisDirection::BottomToTop => (viewport.width / 2.0, viewport.height - along),
        AxisDirection::LeftToRight => (along, viewport.height / 2.0),
        AxisDirection::RightToLeft => (viewport.width - along, viewport.height / 2.0),
    }
}

/// A viewport publishes no range while a builder in it was not built, however often it is laid out
/// before the build: the range of an empty builder would clamp a restored offset for good.
pub(super) fn harness_sliver_layout_builder_unbuilt_holds_the_range_over_every_pass() {
    let axis = AxisDirection::TopToBottom;
    for shrink_wrapping in [false, true] {
        let position = ScrollPosition::fixed(500.0);
        let viewport = if shrink_wrapping {
            box_node(RenderShrinkWrappingViewport::with_offset(
                axis,
                AxisDirection::LeftToRight,
                position.clone(),
            ))
        } else {
            box_node(RenderViewport::with_offset(
                axis,
                AxisDirection::LeftToRight,
                position.clone(),
            ))
        };
        let cell = Rc::new(SliverConstraintsCell::new(SliverBuildInput::Dimensions));
        let mut run = RenderTester::mount(viewport.label("viewport").children([
            sliver_node(RenderSliverLayoutBuilder::new(Rc::clone(&cell))),
            adapted_box(axis, 50.0),
        ]))
        .with_size(viewport_size(axis, MAIN, CROSS))
        .run_layout();
        let viewport = run.id("viewport");
        for pass in 0..3 {
            assert_eq!(
                position.pixels(),
                500.0,
                "shrink-wrapping {shrink_wrapping}, pass {pass}"
            );
            run.owner_mut().mark_needs_layout(viewport);
            run.relayout();
        }

        // Built, the builder is laid out once more, which drops its mark, and then served.
        cell.commit();
        for _ in 0..2 {
            run.owner_mut().mark_needs_layout(viewport);
            run.relayout();
        }
        assert_eq!(position.pixels(), 0.0, "the range of both slivers is out");
        let before = run.owner().counters().nodes_laid_out;
        run.owner_mut().mark_needs_layout(viewport);
        run.relayout();
        let laid_out = run.owner().counters().nodes_laid_out - before;
        assert_eq!(laid_out, 1, "the viewport alone");
    }
}

/// A sliver layout builder publishes into its cell the constraints it is laid
/// out with, whose dimensions are the viewport's cross-axis and main-axis
/// extents and its directions, in each axis direction, and lays its child out
/// under them, taking the child's geometry. The cell asks for a build on the
/// first pass; after a commit, a scroll asks again only of a builder built from
/// its whole constraints, and a resize asks again of both.
pub(super) fn harness_sliver_layout_builder_passes_its_dimensions_to_its_cell() {
    const CONTENT: f64 = 300.0;
    const SCROLLED: f64 = 30.0;
    for axis in AXES {
        for input in [SliverBuildInput::Dimensions, SliverBuildInput::Constraints] {
            let case = format!("{axis:?}, {input:?}");
            let cell = Rc::new(SliverConstraintsCell::new(input));
            let mut run = RenderTester::mount(viewport_at(
                axis,
                ScrollPosition::fixed(0.0),
                sliver_node(RenderSliverLayoutBuilder::new(Rc::clone(&cell)))
                    .label("builder")
                    .child(adapted_box(axis, CONTENT)),
            ))
            .with_size(viewport_size(axis, MAIN, CROSS))
            .run_layout();

            assert_eq!(
                cell.dimensions(),
                Some(SliverLayoutDimensions {
                    cross_axis_extent: CROSS,
                    viewport_main_axis_extent: MAIN,
                    axis_direction: axis,
                    growth_direction: GrowthDirection::Forward,
                }),
                "{case}"
            );
            assert!(
                cell.needs_build(),
                "{case}: the first publish asks for a build"
            );
            let child = run.sliver_geometry(run.id("child"));
            assert_eq!(child.scroll_extent, CONTENT, "{case}");
            assert_eq!(run.sliver_geometry(run.id("builder")), child, "{case}");

            cell.commit();
            let viewport = run.id("viewport");
            run.update::<RenderViewport<ScrollPosition>>(viewport, |viewport| {
                let _ = viewport.set_offset(ScrollPosition::fixed(SCROLLED));
            });
            run.relayout();
            let published = cell.constraints().expect("published on every pass");
            assert_eq!(published.scroll_offset, SCROLLED, "{case}");
            assert_eq!(
                cell.needs_build(),
                input == SliverBuildInput::Constraints,
                "{case}: a scroll changes the constraints and not the dimensions"
            );

            cell.commit();
            run.owner_mut()
                .set_root_constraints(Some(BoxConstraints::tight(viewport_size(
                    axis,
                    MAIN,
                    CROSS / 2.0,
                ))));
            run.relayout();
            assert_eq!(
                cell.dimensions()
                    .map(|dimensions| dimensions.cross_axis_extent),
                Some(CROSS / 2.0),
                "{case}"
            );
            assert!(
                cell.needs_build(),
                "{case}: a resize changes the dimensions"
            );
        }
    }
}

/// The constraints a viewport hands a sliver report the user's scroll
/// direction in scroll-offset terms, as its position states it, in each of the
/// four axis directions: a reversed axis does not flip it (Flutter #79250).
pub(super) fn harness_sliver_constraints_report_the_logical_scroll_direction() {
    for axis in AXES {
        for direction in [
            ScrollDirection::Idle,
            ScrollDirection::Forward,
            ScrollDirection::Reverse,
        ] {
            let cell = Rc::new(SliverConstraintsCell::new(SliverBuildInput::Constraints));
            let _run = RenderTester::mount(viewport_at(
                axis,
                scrolled(0.0, direction),
                sliver_node(RenderSliverLayoutBuilder::new(Rc::clone(&cell)))
                    .child(adapted_box(axis, 2.0 * MAIN)),
            ))
            .with_size(viewport_size(axis, MAIN, CROSS))
            .run_layout();
            assert_eq!(
                cell.constraints()
                    .map(|constraints| constraints.user_scroll_direction),
                Some(direction),
                "{axis:?}, {direction:?}"
            );
        }
    }
}

/// A fractional padding insets its child at both main-axis ends by its
/// fraction of the viewport's main-axis extent, in each axis direction: the
/// sliver's scroll extent grows by both insets and its child is laid out and
/// hit after the leading one. A resized viewport pads by its new extent with
/// no other change. A viewport whose main-axis extent is not finite pads
/// nothing, and a fraction that is negative or not finite is refused.
pub(super) fn harness_sliver_fractional_padding_pads_by_the_viewport_fraction() {
    const FRACTION: f64 = 0.25;
    const CONTENT: f64 = 40.0;
    for axis in AXES {
        let size = viewport_size(axis, MAIN, CROSS);
        let mut run = RenderTester::mount(viewport_at(
            axis,
            ScrollPosition::fixed(0.0),
            sliver_node(
                RenderSliverFractionalPadding::try_new(FRACTION)
                    .expect("a finite nonnegative fraction is valid"),
            )
            .label("padding")
            .child(adapted_box(axis, CONTENT)),
        ))
        .with_size(size)
        .run_layout();

        let inset = MAIN * FRACTION;
        let padding = run.sliver_geometry(run.id("padding"));
        assert_eq!(padding.scroll_extent, CONTENT + 2.0 * inset, "{axis:?}");
        assert_eq!(padding.paint_extent, CONTENT + 2.0 * inset, "{axis:?}");
        let content = Some(run.id("content"));
        for (along, expected) in [
            (inset - 1.0, None),
            (inset + 1.0, content),
            (inset + CONTENT - 1.0, content),
            (inset + CONTENT + 1.0, None),
        ] {
            let (x, y) = at_main_offset(axis, size, along);
            assert_eq!(run.hit_first(x, y), expected, "{axis:?}, {along} along");
        }

        let resized = viewport_size(axis, 2.0 * MAIN, CROSS);
        run.owner_mut()
            .set_root_constraints(Some(BoxConstraints::tight(resized)));
        run.relayout();
        let inset = 2.0 * MAIN * FRACTION;
        assert_eq!(
            run.sliver_geometry(run.id("padding")).scroll_extent,
            CONTENT + 2.0 * inset,
            "{axis:?}: resized"
        );
        let (x, y) = at_main_offset(axis, resized, inset + 1.0);
        assert_eq!(run.hit_first(x, y), content, "{axis:?}: resized");
    }

    let unbounded = RenderTester::mount(
        box_node(RenderShrinkWrappingViewport::new(
            AxisDirection::TopToBottom,
        ))
        .child(
            sliver_node(
                RenderSliverFractionalPadding::try_new(FRACTION)
                    .expect("a finite nonnegative fraction is valid"),
            )
            .label("padding")
            .child(adapted_box(AxisDirection::TopToBottom, CONTENT)),
        ),
    )
    .with_constraints(BoxConstraints::new(0.0, CROSS, 0.0, f64::INFINITY))
    .run_layout();
    assert_eq!(
        unbounded
            .sliver_geometry(unbounded.id("padding"))
            .scroll_extent,
        CONTENT,
        "an unbounded viewport pads nothing"
    );

    // A fraction whose inset is finite but whose two insets together are
    // not pads nothing, rather than publishing an infinite extent.
    let overflowing = RenderTester::mount(viewport_at(
        AxisDirection::TopToBottom,
        ScrollPosition::fixed(0.0),
        sliver_node(
            RenderSliverFractionalPadding::try_new(1e306)
                .expect("a finite nonnegative fraction is valid"),
        )
        .label("padding")
        .child(adapted_box(AxisDirection::TopToBottom, CONTENT)),
    ))
    .with_size(viewport_size(AxisDirection::TopToBottom, MAIN, CROSS))
    .run_layout();
    assert!((MAIN * 1e306).is_finite(), "premise: one inset is finite");
    assert_eq!(
        overflowing
            .sliver_geometry(overflowing.id("padding"))
            .scroll_extent,
        CONTENT,
        "two insets that overflow pad nothing"
    );

    for refused in [-0.1, f64::NAN, f64::INFINITY] {
        assert!(
            RenderSliverFractionalPadding::try_new(refused).is_err(),
            "{refused}"
        );
    }
    let mut padding = RenderSliverFractionalPadding::try_new(0.0).expect("zero is valid");
    assert_eq!(padding.set_fraction(0.0), Ok(RenderUpdateImpact::NONE));
    assert_eq!(padding.set_fraction(0.1), Ok(RenderUpdateImpact::LAYOUT));
    assert!(padding.set_fraction(f64::NAN).is_err());
    assert_eq!(
        padding.fraction(),
        0.1,
        "a refused fraction keeps the last one"
    );
}
