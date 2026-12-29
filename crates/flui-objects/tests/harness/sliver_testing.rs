//! What the rows of the pass-through slivers that place a rectangle over their child's maximum
//! paint rectangle share (`harness/sliver_clip.rs`, `harness/sliver_decorated.rs`): a viewport
//! [`MAIN`] long and [`CROSS`] across in each of the four axis directions, with [`physical`]
//! turning a main and a cross range into the rectangle in the root's coordinates; children whose
//! layout fails as a row says ([`FailingBox`], [`FailingSliver`]) or that report a geometry no
//! ordinary sliver does; and the runs that put such a child through a degraded pass.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use flui_foundation::geometry::{Axis, Point, Rect, Size};
use flui_foundation::inspect::{Fields, Inspect};
use flui_foundation::sync::CrossThreadMutex;
use flui_foundation::{Leaf, Optional, Single};
use flui_objects::{
    RenderColoredBox, RenderConstrainedBox, RenderConstrainedOverflowBox,
    RenderSliverConstrainedCrossAxis, RenderSliverToBoxAdapter, RenderViewport,
};
use flui_painting::Alignment;
use flui_rendering::constraints::{
    AxisDirection, BoxConstraints, SliverConstraints, SliverGeometry,
};
use flui_rendering::context::{
    BoxLayoutContext, PaintContext, SliverHitTestContext, SliverLayoutContext,
};
use flui_rendering::layout::Mounted;
use flui_rendering::parent_data::{BoxParentData, SliverPhysicalParentData};
use flui_rendering::testing::{
    FrameRun, Probe, RenderTester, TreeNode, box_node, seam, sliver_node,
};
use flui_rendering::traits::{RenderBox, RenderSliver};
use flui_rendering::view::{OffsetWriteCause, ScrollPosition};
use flui_rendering::{RenderError, RenderResult};

/// The four axis directions every row runs in.
pub(super) const AXES: [AxisDirection; 4] = [
    AxisDirection::TopToBottom,
    AxisDirection::BottomToTop,
    AxisDirection::LeftToRight,
    AxisDirection::RightToLeft,
];

/// The viewport's extent along its axis, and across it.
pub(super) const MAIN: f64 = 100.0;
pub(super) const CROSS: f64 = 80.0;

/// A size of `main` along `axis` and `cross` across it.
pub(super) fn sized(axis: AxisDirection, main: f64, cross: f64) -> Size {
    if axis.axis() == Axis::Vertical {
        Size::new(cross, main)
    } else {
        Size::new(main, cross)
    }
}

/// The root point `main` from the viewport's leading edge along `axis` and `cross` across it.
pub(super) fn at(axis: AxisDirection, main: f64, cross: f64) -> Point {
    match axis {
        AxisDirection::TopToBottom => Point::new(cross, main),
        AxisDirection::BottomToTop => Point::new(cross, MAIN - main),
        AxisDirection::LeftToRight => Point::new(main, cross),
        AxisDirection::RightToLeft => Point::new(MAIN - main, cross),
    }
}

/// The root rectangle that spans `main` from the viewport's leading edge along `axis` and
/// `cross` across it.
pub(super) fn physical(axis: AxisDirection, main: (f64, f64), cross: (f64, f64)) -> Rect {
    let (near, far) = main;
    let (left, right) = cross;
    match axis {
        AxisDirection::TopToBottom => Rect::from_ltrb(left, near, right, far),
        AxisDirection::BottomToTop => Rect::from_ltrb(left, MAIN - far, right, MAIN - near),
        AxisDirection::LeftToRight => Rect::from_ltrb(near, left, far, right),
        AxisDirection::RightToLeft => Rect::from_ltrb(MAIN - far, left, MAIN - near, right),
    }
}

/// A viewport along `axis` scrolled to `pixels`, around `slivers`.
pub(super) fn viewport(
    axis: AxisDirection,
    pixels: f64,
    slivers: impl IntoIterator<Item = TreeNode>,
) -> TreeNode {
    let cross = if axis.axis() == Axis::Vertical {
        AxisDirection::LeftToRight
    } else {
        AxisDirection::TopToBottom
    };
    slivers.into_iter().fold(
        box_node(RenderViewport::with_offset(
            axis,
            cross,
            ScrollPosition::fixed(pixels),
        ))
        .label("viewport"),
        TreeNode::child,
    )
}

/// Mounts `root` in a viewport-sized window along `axis` and runs a frame with semantics on.
pub(super) fn frame(axis: AxisDirection, root: TreeNode) -> FrameRun {
    RenderTester::mount(root)
        .with_size(sized(axis, MAIN, CROSS))
        .with_semantics_enabled()
        .run_frame()
}

/// A sliver of a plain box `main` long, after the slivers a row tests, so the viewport can scroll
/// past them.
pub(super) fn filler(axis: AxisDirection, main: f64) -> TreeNode {
    let size = sized(axis, main, CROSS);
    sliver_node(RenderSliverToBoxAdapter::new())
        .child(box_node(RenderColoredBox::red(size.width, size.height)))
}

/// Whether the point hits the node labelled `label`.
pub(super) fn hits(run: &FrameRun, label: &str, point: Point) -> bool {
    run.try_id(label)
        .is_some_and(|id| run.hit(point.x, point.y).contains(&id))
}

/// How a [`FailingBox`] lays out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Failure {
    /// It takes its size.
    None,
    /// It returns an error the walk hands back as the pass's error.
    Recoverable,
    /// It returns an error the walk turns into a stand-in.
    Unrecoverable,
    /// It panics, which the walk contains and turns into a stand-in.
    Panic,
}

/// A box of `size` that fails its layout as `failure` says.
#[derive(Debug)]
pub(super) struct FailingBox {
    pub(super) size: Size,
    pub(super) failure: Rc<Cell<Failure>>,
}

impl Inspect for FailingBox {
    fn kind(&self) -> &'static str {
        "FailingBox"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl RenderBox for FailingBox {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> RenderResult<Size> {
        self.failure.get().lay_out("FailingBox")?;
        Ok(ctx.constraints().constrain(self.size))
    }
}

impl Failure {
    /// Fails a layout as the failure says; `Ok` for [`Failure::None`].
    fn lay_out(self, who: &str) -> RenderResult<()> {
        match self {
            Failure::None => Ok(()),
            Failure::Recoverable => Err(RenderError::TextContextBusy),
            Failure::Unrecoverable => Err(RenderError::TextContextUnavailable),
            Failure::Panic => panic!("{who}: a layout that panics"),
        }
    }
}

/// A sliver of content `extent` long that lays out as a sliver adapting one box does and fails
/// as `failure` says, before it lays out its box child, if it has one, at the content's size. It
/// keeps where its last layout that succeeded placed the content, in its paint coordinates, as a
/// sliver that positions children does, and paints a red rectangle there; it takes every hit
/// that reaches it.
#[derive(Debug)]
pub(super) struct FailingSliver {
    extent: f64,
    failure: Rc<Cell<Failure>>,
    placed: Rect,
}

impl FailingSliver {
    /// A sliver of content `extent` long that fails as `failure` says.
    pub(super) fn new(extent: f64, failure: Rc<Cell<Failure>>) -> Self {
        Self {
            extent,
            failure,
            placed: Rect::ZERO,
        }
    }
}

impl Inspect for FailingSliver {
    fn kind(&self) -> &'static str {
        "FailingSliver"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl RenderSliver for FailingSliver {
    type Arity = Optional;
    type ParentData = SliverPhysicalParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Optional, SliverPhysicalParentData>,
    ) -> RenderResult<SliverGeometry> {
        self.failure.get().lay_out("FailingSliver")?;
        let constraints = *ctx.constraints();
        let paint_extent = (self.extent - constraints.scroll_offset)
            .clamp(0.0, constraints.remaining_paint_extent);
        let start = 0.0 - constraints.scroll_offset;
        let cross = constraints.cross_axis_extent;
        if ctx.child_count() > 0 {
            let content = match constraints.axis() {
                Axis::Vertical => Size::new(cross, self.extent),
                Axis::Horizontal => Size::new(self.extent, cross),
            };
            let _: Size = ctx.layout_box_child(0, BoxConstraints::tight(content))?;
        }
        // The content runs from minus the scroll offset; from the far edge of the paint extent
        // where the axis points up or left.
        self.placed = match constraints
            .growth_direction
            .apply_to_axis_direction(constraints.axis_direction)
        {
            AxisDirection::TopToBottom => Rect::from_ltwh(0.0, start, cross, self.extent),
            AxisDirection::LeftToRight => Rect::from_ltwh(start, 0.0, self.extent, cross),
            AxisDirection::BottomToTop => {
                Rect::from_ltwh(0.0, paint_extent - start - self.extent, cross, self.extent)
            }
            AxisDirection::RightToLeft => {
                Rect::from_ltwh(paint_extent - start - self.extent, 0.0, self.extent, cross)
            }
        };
        Ok(SliverGeometry::new(self.extent, paint_extent, 0.0).with_max_paint_extent(self.extent))
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Optional>) {
        ctx.canvas().draw_rect(
            self.placed,
            &flui_painting::paint::Paint::fill(flui_painting::styling::Color::RED),
        );
    }

    fn hit_test(
        &self,
        _ctx: &mut SliverHitTestContext<'_, Optional, SliverPhysicalParentData>,
    ) -> bool {
        true
    }
}

/// The content of the [`FailingSliver`] [`served_from_another_offset`] runs.
pub(super) const SERVED_EXTENT: f64 = 200.0;
/// The offset at which that sliver last lays out.
pub(super) const SERVED_FROM: f64 = 30.0;
/// The offset at which it fails and is then served.
pub(super) const SERVED_AT: f64 = 120.0;

/// A sliver labelled `wrapper`, which `wrap` builds around a [`FailingSliver`]
/// [`SERVED_EXTENT`] long labelled `failing`, and a filler after it, in a viewport that lays
/// them out at [`SERVED_FROM`] pixels. The child then fails as `failure` says at `SERVED_AT`
/// pixels, a pass that hands the wrapper a zero stand-in, after which `failed` is called with the
/// run; a later relayout of the wrapper at `SERVED_AT` serves the poisoned child the geometry it
/// committed at `SERVED_FROM`, and the run is returned after that pass. `failure` is one the walk
/// turns into a stand-in.
pub(super) fn served_from_another_offset<W: 'static>(
    axis: AxisDirection,
    wrap: impl FnOnce(TreeNode) -> TreeNode,
    failure: Failure,
    failed: impl FnOnce(&FrameRun),
) -> FrameRun {
    let cross = if axis.axis() == Axis::Vertical {
        AxisDirection::LeftToRight
    } else {
        AxisDirection::TopToBottom
    };
    let fails = Rc::new(Cell::new(Failure::None));
    let (position, writer) = ScrollPosition::with_writer(0.0);
    let mut run = RenderTester::mount(
        box_node(RenderViewport::with_offset(axis, cross, position))
            .label("viewport")
            .child(
                wrap(
                    sliver_node(FailingSliver::new(SERVED_EXTENT, fails.clone())).label("failing"),
                )
                .label("wrapper"),
            )
            .child(filler(axis, 300.0)),
    )
    .with_size(sized(axis, MAIN, CROSS))
    .run_frame();
    let viewport = run.id("viewport");
    let scroll_to = |run: &mut FrameRun, pixels: f64| {
        writer.set_pixels(pixels, OffsetWriteCause::UserInput);
        run.update::<RenderViewport<ScrollPosition>>(viewport, |_| {});
    };
    scroll_to(&mut run, SERVED_FROM);
    run.pump();
    fails.set(failure);
    scroll_to(&mut run, SERVED_AT);
    assert!(
        run.try_pump().is_ok(),
        "{axis:?} {failure:?}: the walk hands a stand-in"
    );
    failed(&run);
    let wrapper = run.id("wrapper");
    run.update::<W>(wrapper, |_| {});
    assert!(run.try_pump().is_ok(), "{axis:?} {failure:?}: a later pass");
    run
}

/// How a pass-through sliver's child hands back, in a pass a stand-in reached, a geometry equal to
/// the one of an earlier pass, under constraints that place it elsewhere.
#[derive(Debug, Clone, Copy)]
pub(super) enum Degraded {
    /// A box under an overflow box, which a box 60 long holds under a sliver adapter, keeps
    /// failing; the cross axis widens from 40 to 60, which lays the box out again, and the
    /// adapter's extent stays 60.
    DescendantWidened,
    /// A sliver adapter's box child, 1000 long, is poisoned and served the size it committed as
    /// the viewport scrolls from 300 to 400 and to 500, where the adapter's geometry is the same.
    ChildServedWhileScrolling,
    /// A sliver child fails once, so the sliver is handed zero geometry, and lays out again when
    /// the cross axis widens from 40 to 60, its own box child failing in that pass.
    ChildRecoversWidened,
}

impl Degraded {
    /// Every case.
    pub(super) const ALL: [Self; 3] = [
        Self::DescendantWidened,
        Self::ChildServedWhileScrolling,
        Self::ChildRecoversWidened,
    ];
}

/// A sliver labelled `label`, which `wrap` builds around a child degraded as `degraded` says,
/// run to its last pass, and the rectangle, in the root's coordinates, of the sliver's maximum
/// paint rectangle in that pass, where its child lays out.
pub(super) fn degraded_child_run(
    axis: AxisDirection,
    wrap: impl FnOnce(TreeNode) -> TreeNode,
    label: &'static str,
    degraded: Degraded,
) -> (FrameRun, Rect) {
    const NARROW: f64 = 40.0;
    const WIDE: f64 = 60.0;
    const EXTENT: f64 = 60.0;
    let box_fails = Rc::new(Cell::new(Failure::None));
    let failing_box = |main: f64| {
        box_node(FailingBox {
            size: sized(axis, main, WIDE),
            failure: box_fails.clone(),
        })
        .label("failing")
    };
    let widen = |run: &mut FrameRun| {
        let limit = run.id("limit");
        run.update::<RenderSliverConstrainedCrossAxis>(limit, |limit| {
            let _ = limit
                .set_max_extent(WIDE)
                .expect("a finite nonnegative limit");
        });
        assert!(run.try_pump().is_ok(), "{axis:?} {degraded:?}: widened");
    };
    let narrowed = |wrapped: TreeNode| {
        viewport(
            axis,
            0.0,
            [sliver_node(
                RenderSliverConstrainedCrossAxis::try_new(NARROW)
                    .expect("a finite nonnegative limit"),
            )
            .label("limit")
            .child(wrapped)],
        )
    };
    match degraded {
        Degraded::DescendantWidened => {
            let (width, height) = if axis.axis() == Axis::Vertical {
                (None, Some(EXTENT))
            } else {
                (Some(EXTENT), None)
            };
            let mut run = frame(
                axis,
                narrowed(
                    wrap(
                        sliver_node(RenderSliverToBoxAdapter::new()).child(
                            box_node(Mounted::new(RenderConstrainedBox::new(
                                BoxConstraints::tight_for(width, height),
                            )))
                            .child(
                                box_node(Mounted::new(RenderConstrainedOverflowBox::new(
                                    Alignment::TOP_LEFT,
                                    None,
                                    None,
                                    None,
                                    None,
                                    flui_objects::OverflowBoxFit::Max,
                                )))
                                .child(failing_box(EXTENT)),
                            ),
                        ),
                    )
                    .label(label),
                ),
            );
            box_fails.set(Failure::Unrecoverable);
            let failing = run.id("failing");
            run.update::<FailingBox>(failing, |_| {});
            // The box is laid out under tight constraints, so it is its own relayout root: its
            // first failure is the error of the pass that lays it out, and it is poisoned.
            let _ = run.try_pump();
            widen(&mut run);
            (run, physical(axis, (0.0, EXTENT), (0.0, WIDE)))
        }
        Degraded::ChildServedWhileScrolling => {
            const CONTENT: f64 = 1000.0;
            let cross = if axis.axis() == Axis::Vertical {
                AxisDirection::LeftToRight
            } else {
                AxisDirection::TopToBottom
            };
            let (position, writer) = ScrollPosition::with_writer(0.0);
            let mut run = RenderTester::mount(
                box_node(RenderViewport::with_offset(axis, cross, position))
                    .label("viewport")
                    .child(
                        wrap(
                            sliver_node(RenderSliverToBoxAdapter::new())
                                .child(failing_box(CONTENT)),
                        )
                        .label(label),
                    )
                    .child(filler(axis, 300.0)),
            )
            .with_size(sized(axis, MAIN, CROSS))
            .run_frame();
            let viewport = run.id("viewport");
            let scroll_to = |run: &mut FrameRun, pixels: f64| {
                writer.set_pixels(pixels, OffsetWriteCause::UserInput);
                run.update::<RenderViewport<ScrollPosition>>(viewport, |_| {});
                assert!(run.try_pump().is_ok(), "{axis:?} {degraded:?}: at {pixels}");
            };
            scroll_to(&mut run, 300.0);
            box_fails.set(Failure::Unrecoverable);
            let failing = run.id("failing");
            run.update::<FailingBox>(failing, |_| {});
            assert!(
                run.try_pump().is_ok(),
                "{axis:?} {degraded:?}: the box fails"
            );
            scroll_to(&mut run, 400.0);
            scroll_to(&mut run, 500.0);
            (run, physical(axis, (-500.0, CONTENT - 500.0), (0.0, CROSS)))
        }
        Degraded::ChildRecoversWidened => {
            let sliver_fails = Rc::new(Cell::new(Failure::None));
            let mut run = frame(
                axis,
                narrowed(
                    wrap(
                        sliver_node(FailingSliver::new(EXTENT, sliver_fails.clone()))
                            .label("failing_sliver")
                            .child(failing_box(EXTENT)),
                    )
                    .label(label),
                ),
            );
            sliver_fails.set(Failure::Unrecoverable);
            let failing = run.id("failing_sliver");
            run.update::<FailingSliver>(failing, |_| {});
            assert!(
                run.try_pump().is_ok(),
                "{axis:?} {degraded:?}: the sliver fails"
            );
            sliver_fails.set(Failure::None);
            box_fails.set(Failure::Unrecoverable);
            widen(&mut run);
            (run, physical(axis, (0.0, EXTENT), (0.0, WIDE)))
        }
    }
}

/// What turns the direction a sliver's content grows in, in [`flipped_child_runs`].
#[derive(Debug, Clone, Copy)]
pub(super) enum Flip {
    /// The viewport's axis direction is reversed along the same axis.
    Axis,
    /// The viewport's center moves past the sliver, whose growth direction reverses.
    Growth,
}

/// The layout line of the one node of `kind`: its kind and the facts its layout kept.
pub(super) fn layout_line(run: &FrameRun, kind: &str) -> String {
    let layout = seam::layout(run.owner());
    layout
        .lines()
        .find(|line| line.contains(kind))
        .unwrap_or_else(|| panic!("a line of {kind}:\n{layout}"))
        .trim()
        .to_owned()
}

/// Two runs of a sliver labelled `label`, which `wrap` builds around a [`FailingSliver`] 60 long
/// with a box child, scrolled to 20 pixels, before a filler. In the first the sliver fails once,
/// so the wrapper is handed zero geometry, and lays out again as `flip` turns the direction its
/// content grows in, its box child failing in that pass, so the pass is degraded. The second is
/// mounted in the flipped state with nothing failing.
pub(super) fn flipped_child_runs(
    axis: AxisDirection,
    wrap: impl Fn(TreeNode) -> TreeNode,
    label: &'static str,
    flip: Flip,
) -> (FrameRun, FrameRun) {
    const PIXELS: f64 = 20.0;
    const EXTENT: f64 = 60.0;
    let reversed = match axis {
        AxisDirection::TopToBottom => AxisDirection::BottomToTop,
        AxisDirection::BottomToTop => AxisDirection::TopToBottom,
        AxisDirection::LeftToRight => AxisDirection::RightToLeft,
        AxisDirection::RightToLeft => AxisDirection::LeftToRight,
    };
    let tree =
        |axis: AxisDirection, sliver_fails: &Rc<Cell<Failure>>, box_fails: &Rc<Cell<Failure>>| {
            let child = sliver_node(FailingSliver::new(EXTENT, sliver_fails.clone()))
                .label("failing_sliver")
                .child(
                    box_node(FailingBox {
                        size: sized(axis, EXTENT, CROSS),
                        failure: box_fails.clone(),
                    })
                    .label("failing"),
                );
            viewport(
                axis,
                PIXELS,
                [wrap(child).label(label), filler(axis, 300.0)],
            )
        };
    let sliver_fails = Rc::new(Cell::new(Failure::None));
    let box_fails = Rc::new(Cell::new(Failure::None));
    let mut run = frame(axis, tree(axis, &sliver_fails, &box_fails));
    sliver_fails.set(Failure::Unrecoverable);
    let failing_sliver = run.id("failing_sliver");
    run.update::<FailingSliver>(failing_sliver, |_| {});
    assert!(
        run.try_pump().is_ok(),
        "{axis:?} {flip:?}: the sliver fails"
    );
    sliver_fails.set(Failure::None);
    box_fails.set(Failure::Unrecoverable);
    let failing = run.id("failing");
    run.update::<FailingBox>(failing, |_| {});
    let viewport = run.id("viewport");
    run.update::<RenderViewport<ScrollPosition>>(viewport, |viewport| {
        let _ = match flip {
            Flip::Axis => viewport.set_axis_direction(reversed),
            Flip::Growth => viewport.set_center(Some(1)),
        };
    });
    assert!(run.try_pump().is_ok(), "{axis:?} {flip:?}: flipped");

    let healthy = Rc::new(Cell::new(Failure::None));
    let control = match flip {
        Flip::Axis => frame(reversed, tree(reversed, &healthy, &healthy)),
        Flip::Growth => {
            let mut control = frame(axis, tree(axis, &healthy, &healthy));
            let viewport = control.id("viewport");
            control.update::<RenderViewport<ScrollPosition>>(viewport, |viewport| {
                let _ = viewport.set_center(Some(1));
            });
            control.pump();
            control
        }
    };
    (run, control)
}

/// A leaf sliver of endless content: its scroll extent and its maximum paint extent are
/// infinite, and it paints and caches what the viewport leaves it. It keeps the constraints it
/// was last laid out under.
#[derive(Debug)]
pub(super) struct EndlessSliver {
    pub(super) constraints: Rc<RefCell<Option<SliverConstraints>>>,
}

impl Inspect for EndlessSliver {
    fn kind(&self) -> &'static str {
        "EndlessSliver"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl RenderSliver for EndlessSliver {
    type Arity = Leaf;
    type ParentData = SliverPhysicalParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Leaf, SliverPhysicalParentData>,
    ) -> RenderResult<SliverGeometry> {
        let constraints = *ctx.constraints();
        *self.constraints.borrow_mut() = Some(constraints);
        Ok(
            SliverGeometry::new(f64::INFINITY, constraints.remaining_paint_extent, 0.0)
                .with_max_paint_extent(f64::INFINITY)
                .with_cache_extent(constraints.remaining_cache_extent),
        )
    }

    fn hit_test_self(&self, _main: f64, _cross: f64) -> bool {
        true
    }
}

/// A leaf sliver that reports `geometry` whatever its constraints and takes a hit wherever the
/// viewport delivers one: geometry the commit accepts that no sliver of this crate reports.
#[derive(Debug)]
struct FixedGeometrySliver {
    geometry: SliverGeometry,
}

impl Inspect for FixedGeometrySliver {
    fn kind(&self) -> &'static str {
        "FixedGeometrySliver"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl RenderSliver for FixedGeometrySliver {
    type Arity = Leaf;
    type ParentData = SliverPhysicalParentData;

    fn perform_layout(
        &mut self,
        _ctx: &mut SliverLayoutContext<'_, Leaf, SliverPhysicalParentData>,
    ) -> RenderResult<SliverGeometry> {
        Ok(self.geometry)
    }

    fn hit_test_self(&self, _main: f64, _cross: f64) -> bool {
        true
    }
}

/// A sliver labelled `fixed` that reports `geometry`.
pub(super) fn fixed(geometry: SliverGeometry) -> TreeNode {
    sliver_node(FixedGeometrySliver { geometry }).label("fixed")
}

/// A sliver that lays its child out under its own constraints with an infinite cross-axis
/// extent and hands the child's geometry on: a parent the commit accepts (the constraints ask
/// only for a cross extent of at least zero) that no sliver of this crate is.
#[derive(Debug)]
pub(super) struct UnboundedCrossAxisSliver;

impl Inspect for UnboundedCrossAxisSliver {
    fn kind(&self) -> &'static str {
        "UnboundedCrossAxisSliver"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl RenderSliver for UnboundedCrossAxisSliver {
    type Arity = Single;
    type ParentData = SliverPhysicalParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Single, SliverPhysicalParentData>,
    ) -> RenderResult<SliverGeometry> {
        let mut constraints = *ctx.constraints();
        constraints.cross_axis_extent = f64::INFINITY;
        ctx.layout_child(0, constraints)
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Single>) {
        ctx.paint_child();
    }

    fn hit_test(
        &self,
        ctx: &mut SliverHitTestContext<'_, Single, SliverPhysicalParentData>,
    ) -> bool {
        ctx.hit_test_child_at_layout_offset(0)
    }
}

/// Keeps the fields of every error event.
#[derive(Clone, Default)]
struct ErrorLog(Arc<CrossThreadMutex<String>>);

impl tracing::Subscriber for ErrorLog {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        *metadata.level() == tracing::Level::ERROR
    }

    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        struct Fields<'a>(&'a mut String);
        impl tracing::field::Visit for Fields<'_> {
            fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                let _ = std::fmt::Write::write_fmt(self.0, format_args!("{field}={value:?} "));
            }
        }
        event.record(&mut Fields(&mut self.0.lock()));
    }

    fn enter(&self, _: &tracing::span::Id) {}

    fn exit(&self, _: &tracing::span::Id) {}
}

/// What `run` returns, and the errors reported while it ran. A layout that fails below the root
/// reaches its caller nowhere else: the pipeline reports the error and serves what the object
/// last committed.
pub(super) fn reported<T>(run: impl FnOnce() -> T) -> (T, String) {
    let log = ErrorLog::default();
    let result = tracing::subscriber::with_default(log.clone(), run);
    let reported = log.0.lock().clone();
    (result, reported)
}

/// Asserts that `log` holds one refusal, of the answer `extent` for the item at `index`, charged
/// to `render_object`.
pub(super) fn assert_refused_extent(
    log: &str,
    render_object: &str,
    index: usize,
    extent: f64,
    case: &str,
) {
    let named = format!(
        "RefusedExtent {{ render_object: {render_object:?}, index: {index}, extent: {extent:?} }}"
    );
    assert_eq!(
        log.matches(&named).count(),
        1,
        "{case}: one report names the item and its answer: {log}"
    );
}
