//! A render object whose paint panics is left out of its frame (ADR-0478): the walk fills its
//! box with `error_fill`, leaves its subtree out of the picture, the hit test and the semantics,
//! and goes on; the node is poisoned until its own invalidation, and the owner reports it once
//! per streak, bounded per take.

use std::cell::Cell;
use std::rc::Rc;

use flui_foundation::geometry::{Offset, Point, Rect, Size};
use flui_foundation::{RenderId, Variable};
use flui_objects::{RenderColoredBox, RenderFlex, RenderRepaintBoundary, RenderViewport};
use flui_painting::paint::Paint;
use flui_painting::styling::Color;
use flui_rendering::layout::Mounted;
use flui_rendering::{
    constraints::{AxisDirection, BoxConstraints, SliverGeometry},
    context::{BoxHitTestContext, BoxLayoutContext, PaintContext, SliverLayoutContext},
    error::error_fill,
    parent_data::{BoxParentData, SliverPhysicalParentData},
    pipeline::{PAINT_PANIC_REPORT_BOUND, PaintPanicSite, PipelineOwner},
    testing::{DrawList, FrameRun, Probe, RenderTester, SceneHost, box_node, sliver_node, tree},
    traits::{PaintEffects, PaintOpacity, RenderBox, RenderSliver},
    view::ScrollPosition,
};

/// What a test sets on a [`Trip`] and reads back from it.
#[derive(Clone, Default)]
struct Switches {
    /// While set, `paint` panics.
    armed: Rc<Cell<bool>>,
    /// While set, `paint_effects` panics.
    effects_armed: Rc<Cell<bool>>,
    /// The paints asked of the node, the panicking ones included.
    paints: Rc<Cell<usize>>,
    /// The effect descriptors asked of the node, the panicking ones included.
    effects: Rc<Cell<usize>>,
    /// While `Some(n)`, `paint` panics once the node has been asked to paint more than `n`
    /// times.
    fails_after: Rc<Cell<Option<usize>>>,
    /// The layouts the node ran.
    layouts: Rc<Cell<usize>>,
}

/// Counts one more call on `count`.
fn bump(count: &Cell<usize>) {
    count.set(count.get() + 1);
}

/// The line [`fail_if_armed`]'s panic is raised at.
const TRIP_ARMED_LINE: u32 = line!() + 4;

/// `Trip`'s armed paint: panics while `failing`.
fn fail_if_armed(failing: bool) {
    assert!(!failing, "Trip: armed");
}

impl Switches {
    fn armed() -> Self {
        let switches = Self::default();
        switches.arm(true);
        switches
    }

    fn arm(&self, armed: bool) {
        self.armed.set(armed);
    }

    fn paints(&self) -> usize {
        self.paints.get()
    }

    fn layouts(&self) -> usize {
        self.layouts.get()
    }

    fn trip(&self) -> Trip {
        Trip {
            switches: self.clone(),
            opacity: None,
        }
    }

    fn trip_with_opacity(&self, opacity: f64) -> Trip {
        Trip {
            switches: self.clone(),
            opacity: Some(opacity),
        }
    }
}

/// A 40 by 40 box that draws itself green, then its children at their offsets, and hits itself
/// within its bounds after its children.
#[derive(Debug)]
struct Trip {
    switches: Switches,
    opacity: Option<f64>,
}

impl std::fmt::Debug for Switches {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Switches").finish_non_exhaustive()
    }
}

impl flui_foundation::inspect::Inspect for Trip {
    fn kind(&self) -> &'static str {
        "Trip"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for Trip {
    type Arity = Variable;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        bump(&self.switches.layouts);
        let constraints = *ctx.constraints();
        for index in 0..ctx.child_count() {
            ctx.layout_child(index, constraints.loosen())?;
        }
        Ok(constraints.constrain(Size::new(40.0, 40.0)))
    }

    fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Variable, BoxParentData>) -> bool {
        if !ctx.is_within_own_size() {
            return false;
        }
        for index in (0..ctx.child_count()).rev() {
            if ctx.hit_test_child_at_layout_offset(index) {
                return true;
            }
        }
        ctx.register_self_hit_entry();
        true
    }

    fn paint_effects(&self, _size: Size) -> Option<PaintEffects> {
        bump(&self.switches.effects);
        assert!(!self.switches.effects_armed.get(), "Trip: effects armed");
        self.opacity
            .map(|opacity| PaintEffects::NONE.with_opacity(PaintOpacity::new(opacity)))
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Variable>) {
        bump(&self.switches.paints);
        let size = ctx.size();
        ctx.canvas().draw_rect(
            Rect::from_origin_size(flui_foundation::geometry::Point::ZERO, size),
            &Paint::fill(Color::GREEN),
        );
        // Drawn before the panic, so a fill that keeps what the paint recorded shows green.
        let failing = self.switches.armed.get()
            || self
                .switches
                .fails_after
                .get()
                .is_some_and(|after| self.switches.paints.get() > after);
        fail_if_armed(failing);
        ctx.paint_children();
    }
}

/// A 20 by 20 blue leaf that names itself to assistive technology.
#[derive(Debug)]
struct Labelled(&'static str);

impl flui_foundation::inspect::Inspect for Labelled {
    fn kind(&self) -> &'static str {
        "Labelled"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for Labelled {
    type Arity = flui_foundation::Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, flui_foundation::Leaf, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok(ctx.constraints().constrain(Size::new(20.0, 20.0)))
    }

    fn hit_test(
        &self,
        ctx: &mut BoxHitTestContext<'_, flui_foundation::Leaf, BoxParentData>,
    ) -> bool {
        if !ctx.is_within_own_size() {
            return false;
        }
        ctx.register_self_hit_entry();
        true
    }

    fn paint(&self, ctx: &mut PaintContext<'_, flui_foundation::Leaf>) {
        let size = ctx.size();
        ctx.canvas().draw_rect(
            Rect::from_origin_size(flui_foundation::geometry::Point::ZERO, size),
            &Paint::fill(Color::BLUE),
        );
    }

    fn describe_semantics_configuration(
        &self,
        config: &mut flui_semantics::SemanticsConfiguration,
    ) {
        config.set_semantics_boundary(true);
        config.set_label(self.0);
    }
}

/// A sliver 30 deep along its axis, across its own cross extent when it reports one and the whole
/// cross extent otherwise, whose paint panics while its
/// switches are armed.
#[derive(Debug)]
struct TripSliver {
    switches: Switches,
    cross: Option<f64>,
}

impl flui_foundation::inspect::Inspect for TripSliver {
    fn kind(&self) -> &'static str {
        "TripSliver"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderSliver for TripSliver {
    type Arity = flui_foundation::Leaf;
    type ParentData = SliverPhysicalParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Self::Arity, Self::ParentData>,
    ) -> flui_rendering::RenderResult<SliverGeometry> {
        let paint = 30.0_f64.min(ctx.constraints().remaining_paint_extent);
        let geometry = SliverGeometry::new(30.0, paint, 0.0);
        Ok(match self.cross {
            Some(cross) => geometry.with_cross_axis_extent(cross),
            None => geometry,
        })
    }

    fn paint(&self, _ctx: &mut PaintContext<'_, Self::Arity>) {
        bump(&self.switches.paints);
        assert!(!self.switches.armed.get(), "TripSliver: armed");
    }
}

/// `Flex(row) -> [Trip("trip") -> Labelled("inside"), RenderColoredBox("sibling"), RenderColoredBox]`
/// at 100 by 40:
/// the trip at the origin, 40 by 40, its child at its origin, the two siblings 20 by 40 after it.
fn trip_beside_a_sibling(switches: &Switches) -> FrameRun {
    RenderTester::mount(
        box_node(Mounted::new(RenderFlex::row()))
            .child(
                box_node(switches.trip())
                    .label("trip")
                    .child(box_node(Labelled("inside")).label("inside")),
            )
            .child(box_node(RenderColoredBox::red(20.0, 40.0)).label("sibling"))
            .child(box_node(RenderColoredBox::red(20.0, 40.0))),
    )
    .with_size(Size::new(100.0, 40.0))
    .with_semantics_enabled()
    .try_run_frame()
    .expect("a paint panic is contained in its node")
}

/// Whether the semantics of `run`'s last frame name `label`.
fn has_semantics_label(run: &FrameRun, label: &str) -> bool {
    fn walk(
        owner: &flui_semantics::SemanticsOwner,
        id: flui_foundation::SemanticsId,
        label: &str,
    ) -> bool {
        let Some(node) = owner.get(id) else {
            return false;
        };
        node.label() == Some(label)
            || node
                .children()
                .iter()
                .any(|&child| walk(owner, child, label))
    }
    let owner = run.owner().semantics_owner().expect("semantics enabled");
    owner.root().is_some_and(|root| walk(owner, root, label))
}

/// One frame of `run` that must not fail.
fn frame(run: &mut FrameRun) {
    run.try_pump()
        .expect("a paint panic is contained in its node");
}

/// The box of a render object whose paint panics is filled with `error_fill`, its own drawing
/// and its subtree's are left out, the frame is presented and the report names the object; a
/// sliver's fill covers its paint extent along its axis from the side its axis direction starts,
/// one row per direction, and across its own cross extent when it reports one.
///
/// Fails against a walk that fails the frame on a paint panic, keeps what the paint recorded
/// before it panicked (green), paints the subtree, or places a sliver's fill at its scroll-start
/// side under a reversed axis or across the viewport's cross extent where it reports its own.
#[test]
fn a_paint_panic_fills_its_box_and_presents_the_frame() {
    assert_eq!(
        error_fill(),
        if cfg!(debug_assertions) {
            Color::from_argb(0xF090_0000)
        } else {
            Color::from_argb(0xF0C0_C0C0)
        },
        "the fill is dark red in a debug build and grey in a release one"
    );

    let switches = Switches::armed();
    let run = trip_beside_a_sibling(&switches);
    assert!(run.painted(), "the frame of a paint panic is presented");
    let drawn = run.draw_list();
    assert_eq!(
        drawn.rects_of(error_fill()),
        [Rect::from_ltwh(0.0, 0.0, 40.0, 40.0)],
        "the node's box is filled"
    );
    assert_eq!(
        drawn.rects_of(Color::GREEN),
        [],
        "the node's own drawing is left out"
    );
    assert_eq!(
        drawn.rects_of(Color::BLUE),
        [],
        "the node's subtree is left out"
    );
    assert_eq!(
        drawn.rects().len(),
        3,
        "the siblings are drawn: {:?}",
        drawn.rects()
    );
    let [panic] = run.paint_panics() else {
        panic!("one report, got {:?}", run.paint_panics());
    };
    assert_eq!(panic.render_id, run.id("trip"));
    assert_eq!(panic.render_object, "Trip");
    assert_eq!(panic.site, PaintPanicSite::Paint);
    assert_eq!(panic.payload_text.as_deref(), Some("Trip: armed"));
    assert!(!panic.internal_invariant);

    let cases = [
        (
            AxisDirection::TopToBottom,
            None,
            Rect::from_ltwh(0.0, 0.0, 100.0, 30.0),
        ),
        (
            AxisDirection::BottomToTop,
            None,
            Rect::from_ltwh(0.0, 70.0, 100.0, 30.0),
        ),
        (
            AxisDirection::LeftToRight,
            None,
            Rect::from_ltwh(0.0, 0.0, 30.0, 100.0),
        ),
        (
            AxisDirection::RightToLeft,
            None,
            Rect::from_ltwh(70.0, 0.0, 30.0, 100.0),
        ),
        (
            AxisDirection::TopToBottom,
            Some(50.0),
            Rect::from_ltwh(0.0, 0.0, 50.0, 30.0),
        ),
    ];
    for (axis, own_cross, filled) in cases {
        let cross = match axis {
            AxisDirection::TopToBottom | AxisDirection::BottomToTop => AxisDirection::LeftToRight,
            AxisDirection::LeftToRight | AxisDirection::RightToLeft => AxisDirection::TopToBottom,
        };
        let switches = Switches::armed();
        let run = RenderTester::mount(
            box_node(RenderViewport::with_offset(
                axis,
                cross,
                ScrollPosition::fixed(0.0),
            ))
            .child(
                sliver_node(TripSliver {
                    switches,
                    cross: own_cross,
                })
                .label("sliver"),
            ),
        )
        .with_size(Size::new(100.0, 100.0))
        .try_run_frame()
        .expect("a sliver's paint panic is contained in its node");
        assert_eq!(
            run.draw_list().rects_of(error_fill()),
            [filled],
            "{axis:?} {own_cross:?}: the sliver's fill covers its paint extent from its leading edge, \
             across its own cross extent when it has one"
        );
        assert_eq!(run.paint_panics().len(), 1, "{axis:?}");
        let shown = run.owner().presented_nodes(flui_layer::TrackTime::REST);
        assert_eq!(
            shown.last().map(|node| (node.id, node.rect)),
            Some((run.id("sliver"), filled)),
            "{axis:?} {own_cross:?}: the window is said to show the box it fills"
        );
    }
}

/// A sibling's repaint repaints the boundary both share, and the poisoned node is not asked to
/// paint again: its fill is replayed.
///
/// Fails against a walk that retries a poisoned node whenever its boundary repaints: the node
/// panics on every frame of its sibling.
#[test]
fn a_poisoned_node_is_skipped_when_a_sibling_repaints_its_boundary() {
    let switches = Switches::armed();
    let mut run = trip_beside_a_sibling(&switches);
    assert_eq!(switches.paints(), 1);
    let sibling = run.id("sibling");
    for _ in 0..60 {
        run.owner_mut().mark_needs_paint(sibling);
        frame(&mut run);
        assert!(run.painted(), "the sibling's repaint presents a frame");
        assert_eq!(
            switches.paints(),
            1,
            "the poisoned node is not painted again"
        );
        assert_eq!(
            run.draw_list().rects_of(error_fill()),
            [Rect::from_ltwh(0.0, 0.0, 40.0, 40.0)],
            "the fill stays in the frame"
        );
    }
    assert_eq!(run.paint_panics().len(), 1);
}

/// A descendant's paint mark reaches the poisoned node on its way to the boundary, and the node
/// is not retried for it; the descendant, left out of the frame, keeps its flag, so its later
/// marks ask for no frame.
///
/// The descendant painted before the node panicked, so its first mark finds it clean and reaches
/// the node. Fails against a retry on `needs_paint` alone, which every mark below the node sets.
#[test]
fn a_descendants_mark_does_not_retry_a_poisoned_node() {
    let switches = Switches::default();
    let mut run = trip_beside_a_sibling(&switches);
    let trip = run.id("trip");
    let inside = run.id("inside");
    switches.arm(true);
    run.owner_mut().mark_needs_paint(trip);
    frame(&mut run);
    assert_eq!(
        switches.paints(),
        2,
        "premise: the node painted, then panicked"
    );

    run.owner_mut().mark_needs_paint(inside);
    assert!(
        !run.is_clean(),
        "premise: the clean descendant's mark asks for a frame"
    );
    frame(&mut run);
    for _ in 0..60 {
        run.owner_mut().mark_needs_paint(inside);
        assert!(
            run.is_clean(),
            "a flagged descendant's mark asks for no frame"
        );
        frame(&mut run);
    }
    assert_eq!(
        switches.paints(),
        2,
        "a descendant's mark does not retry the node"
    );
    assert_eq!(run.paint_panics().len(), 1);
}

/// Each of the node's own invalidations retries its paint: a paint mark, a mark sent through an
/// invalidation handle and drained, a layout under new constraints, a composited-layer update, a
/// relocation to another parent and a reassemble. Between them, a frame that invalidates nothing of
/// the node leaves it out.
///
/// Fails against a skip placed before the node's flags are taken (its next mark is refused as
/// already pending), and against a mark source that sets `needs_paint` without the node's own
/// change.
#[test]
fn a_poisoned_node_retries_on_each_own_invalidation() {
    type Invalidate = fn(&mut FrameRun, RenderId);
    // Each row: its name, the invalidation, and the reports its three panics make. A reassemble
    // clears the table, since a hot reload may have replaced the code, so each panic after one
    // starts a streak of its own.
    let rows: [(&str, Invalidate, usize); 6] = [
        (
            "mark_needs_paint",
            |run, trip| run.owner_mut().mark_needs_paint(trip),
            1,
        ),
        (
            "a handle's mark",
            |run, trip| {
                run.owner()
                    .render_invalidation_handle(trip)
                    .expect("an attached node has a handle")
                    .mark_needs_paint()
                    .expect("the owner takes the mark");
            },
            1,
        ),
        (
            "layout under new constraints",
            |run, trip| {
                let height = match flui_rendering::testing::inspect::box_geometry(run.owner(), trip)
                {
                    Some(size) if size.height == 40.0 => 30.0,
                    _ => 40.0,
                };
                run.owner_mut()
                    .set_root_constraints(Some(BoxConstraints::tight(Size::new(100.0, height))));
            },
            1,
        ),
        (
            "a composited-layer update",
            |run, trip| {
                run.owner_mut().mark_needs_composited_layer_update(trip);
            },
            1,
        ),
        (
            "a relocation to another parent",
            |run, trip| {
                let first = run.id("first");
                let second = run.id("second");
                let to = if run.owner().render_tree().parent(trip) == Some(first) {
                    second
                } else {
                    first
                };
                let token = run
                    .owner_mut()
                    .detach_render_subtrees(&[trip])
                    .expect("an attached subtree");
                flui_rendering::testing::append_child(run.owner_mut(), to, trip);
                run.owner_mut()
                    .attach_render_subtrees(token)
                    .expect("the same subtree, at its new position");
            },
            1,
        ),
        ("a reassemble", |run, _| run.owner_mut().reassemble(), 3),
    ];
    for (row, invalidate, reports) in rows {
        let switches = Switches::armed();
        let mut run = RenderTester::mount(
            box_node(Mounted::new(RenderFlex::row()))
                .child(
                    box_node(Mounted::new(RenderFlex::row()))
                        .label("first")
                        .child(box_node(switches.trip_with_opacity(0.5)).label("trip")),
                )
                .child(box_node(Mounted::new(RenderFlex::row())).label("second"))
                .child(box_node(RenderColoredBox::red(20.0, 40.0)).label("sibling")),
        )
        .with_size(Size::new(100.0, 40.0))
        .try_run_frame()
        .expect("a paint panic is contained in its node");
        assert_eq!(switches.paints(), 1, "{row}: premise");
        let trip = run.id("trip");
        let sibling = run.id("sibling");

        run.owner_mut().mark_needs_paint(sibling);
        frame(&mut run);
        assert_eq!(
            switches.paints(),
            1,
            "{row}: a sibling's repaint leaves the node out"
        );

        invalidate(&mut run, trip);
        frame(&mut run);
        assert_eq!(
            switches.paints(),
            2,
            "{row}: the node's own invalidation retries it"
        );

        invalidate(&mut run, trip);
        frame(&mut run);
        assert_eq!(switches.paints(), 3, "{row}: and its next one again");
        assert_eq!(
            run.paint_panics().len(),
            reports,
            "{row}: one report per streak"
        );
    }
}

/// A node marked for paint every frame panics every frame and is reported once.
///
/// Fails against a report per poisoning rather than per streak.
#[test]
fn a_node_marked_every_frame_reports_its_panic_once() {
    let switches = Switches::armed();
    let mut run = trip_beside_a_sibling(&switches);
    let trip = run.id("trip");
    for _ in 0..60 {
        run.owner_mut().mark_needs_paint(trip);
        frame(&mut run);
    }
    assert_eq!(
        switches.paints(),
        61,
        "the node is retried on each of its marks"
    );
    assert_eq!(run.paint_panics().len(), 1, "and reported once");
}

/// A node that paints after a streak draws itself again, with no fill left of the streak, and
/// its next panic opens a new streak that is reported.
///
/// Fails against a report latch only a success should clear but never does, and against a fill
/// replayed as the node's content once it recovered.
#[test]
fn a_recovered_node_reports_its_next_panic() {
    let switches = Switches::armed();
    let mut run = trip_beside_a_sibling(&switches);
    let trip = run.id("trip");

    switches.arm(false);
    run.owner_mut().mark_needs_paint(trip);
    frame(&mut run);
    let drawn = run.draw_list();
    assert_eq!(
        drawn.rects_of(error_fill()),
        [],
        "no fill after the node paints"
    );
    assert_eq!(
        drawn.rects_of(Color::GREEN).len(),
        1,
        "the node draws itself"
    );
    assert_eq!(drawn.rects_of(Color::BLUE).len(), 1, "and its subtree");

    let sibling = run.id("sibling");
    run.owner_mut().mark_needs_paint(sibling);
    frame(&mut run);
    assert_eq!(
        run.draw_list().rects_of(error_fill()),
        [],
        "nor in the frame after it"
    );

    switches.arm(true);
    run.owner_mut().mark_needs_paint(trip);
    frame(&mut run);
    assert_eq!(run.paint_panics().len(), 2, "the next panic is reported");
}

/// A target of a composited-layer update whose effects panic sends its boundary to a repaint
/// that fills the target's box without asking its paint again, and paints the other target of
/// the same update with its new effects; that target's flag is consumed, so its next update is
/// served.
///
/// Fails against a layer update that keeps the content as it was (the panicking effects stay
/// visible, the other target's flag stays set and refuses its next mark).
#[test]
fn a_layer_update_panic_repaints_the_boundary_without_the_node() {
    let switches = Switches::default();
    let other = Switches::default();
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let (root, registry) = tree::mount(
        &mut owner,
        box_node(Mounted::new(RenderRepaintBoundary)).child(
            box_node(Mounted::new(RenderFlex::row()))
                .child(box_node(switches.trip_with_opacity(0.5)).label("trip"))
                .child(box_node(other.trip_with_opacity(0.5)).label("other")),
        ),
    );
    owner.set_root_id(Some(root));
    owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(100.0, 40.0))));
    let trip = registry.get("trip").expect("labelled");
    let other_id = registry.get("other").expect("labelled");
    let mut scene = SceneHost::new();
    scene.run_frame(&mut owner).expect("the first frame paints");
    assert_eq!((switches.paints(), other.paints()), (1, 1));

    switches.effects_armed.set(true);
    let effects = switches.effects.get();
    flui_rendering::testing::edit_render_object::<Trip, _>(&mut owner, other_id, |object| {
        object.opacity = Some(0.25);
    });
    owner.mark_needs_composited_layer_update(trip);
    owner.mark_needs_composited_layer_update(other_id);
    let tree = scene
        .run_frame(&mut owner)
        .expect("a layer update's panic is contained in its node")
        .expect("the boundary is repainted");
    let taken = owner.take_paint_panics();
    let [panic] = taken.panics.as_slice() else {
        panic!("one report, got {taken:?}");
    };
    assert_eq!(
        (panic.render_id, panic.site),
        (trip, PaintPanicSite::LayerUpdate)
    );
    assert_eq!(
        switches.paints(),
        1,
        "the caught node's paint is not asked again"
    );
    assert_eq!(
        switches.effects.get() - effects,
        1,
        "its effects are asked once in the pass"
    );
    assert_eq!(
        flui_rendering::testing::DrawList::of_scene(Some(scene.version()), |_| true)
            .rects_of(error_fill()),
        [Rect::from_ltwh(0.0, 0.0, 40.0, 40.0)],
        "the caught node's box is filled"
    );
    assert_eq!(other.paints(), 2, "the other target is repainted");
    let alphas = flui_rendering::testing::inspect::opacity_alphas(&tree);
    assert_eq!(
        alphas.len(),
        1,
        "only the other target keeps an effect: {alphas:?}"
    );
    assert!(
        (alphas[0] - 0.25).abs() < 0.01,
        "with its new alpha: {alphas:?}"
    );

    flui_rendering::testing::edit_render_object::<Trip, _>(&mut owner, other_id, |object| {
        object.opacity = Some(0.75);
    });
    owner.mark_needs_composited_layer_update(other_id);
    let tree = scene
        .run_frame(&mut owner)
        .expect("the next update is served")
        .expect("and presents a frame");
    let alphas = flui_rendering::testing::inspect::opacity_alphas(&tree);
    assert_eq!(alphas.len(), 1, "{alphas:?}");
    assert!(
        (alphas[0] - 0.75).abs() < 0.01,
        "the other target's flag was consumed: {alphas:?}"
    );
}

/// A node three boundaries deep panics under its own opacity in a pass that serves its nested
/// boundaries both from the queue and at their parents' slots: it is painted once, the sibling
/// after it draws where it stands with no effect left open, and the next frame, a sibling's
/// repaint, draws the same as this one.
///
/// Fails against a walk that leaves the node's effect open (the sibling is drawn inside it or
/// shifted) or that reads the poison from its own set, painting a node twice in one pass.
#[test]
fn a_contained_panic_leaves_the_walk_balanced() {
    let switches = Switches::armed();
    let mut run = RenderTester::mount(
        box_node(Mounted::new(RenderRepaintBoundary)).child(
            box_node(Mounted::new(RenderRepaintBoundary)).child(
                box_node(Mounted::new(RenderRepaintBoundary)).child(
                    box_node(Mounted::new(RenderFlex::row()))
                        .child(
                            box_node(switches.trip_with_opacity(0.5))
                                .label("trip")
                                .child(box_node(Labelled("inside"))),
                        )
                        .child(box_node(RenderColoredBox::red(20.0, 40.0)).label("sibling")),
                ),
            ),
        ),
    )
    .with_size(Size::new(100.0, 40.0))
    .try_run_frame()
    .expect("a paint panic is contained in its node");
    assert_eq!(switches.paints(), 1, "painted once in the pass");
    assert_eq!(
        run.paint().opacities(),
        Vec::<f64>::new(),
        "no effect left open"
    );
    let drawn = run.draw_list().rects();
    assert_eq!(
        drawn,
        [
            (Rect::from_ltwh(0.0, 0.0, 40.0, 40.0), error_fill()),
            (Rect::from_ltwh(40.0, 0.0, 20.0, 40.0), Color::RED),
        ],
        "the fill, then the sibling where it stands"
    );

    let sibling = run.id("sibling");
    run.owner_mut().mark_needs_paint(sibling);
    frame(&mut run);
    assert_eq!(switches.paints(), 1);
    assert_eq!(
        run.draw_list().rects(),
        drawn,
        "the next frame draws the same"
    );
}

/// A point in a filled box hits the node and nothing below it; once the node paints again its
/// child is hit there again.
///
/// Fails against a hole that writes no child order: the hit test reaches the invisible child.
#[test]
fn a_hole_hits_only_its_node() {
    let switches = Switches::default();
    let mut run = trip_beside_a_sibling(&switches);
    let trip = run.id("trip");
    let inside = run.id("inside");
    assert!(
        run.hit(5.0, 5.0).contains(&inside),
        "premise: the child is hit"
    );

    switches.arm(true);
    run.owner_mut().mark_needs_paint(trip);
    frame(&mut run);
    let hit = run.hit(5.0, 5.0);
    assert!(hit.contains(&trip), "the node is hit: {hit:?}");
    assert!(!hit.contains(&inside), "its child is not: {hit:?}");

    switches.arm(false);
    run.owner_mut().mark_needs_paint(trip);
    frame(&mut run);
    assert!(
        run.hit(5.0, 5.0).contains(&inside),
        "the child is hit after recovery"
    );
}

/// A node that enters the poison leaves its subtree out of the semantics, and its recovery
/// brings it back.
///
/// Fails against a table change that marks no semantics: the subtree stays published, or does
/// not come back.
#[test]
fn a_hole_leaves_its_subtree_out_of_semantics() {
    let switches = Switches::default();
    let mut run = trip_beside_a_sibling(&switches);
    let trip = run.id("trip");
    assert!(has_semantics_label(&run, "inside"), "premise: published");

    switches.arm(true);
    run.owner_mut().mark_needs_paint(trip);
    frame(&mut run);
    assert!(
        !has_semantics_label(&run, "inside"),
        "a poisoned node's subtree is left out"
    );

    switches.arm(false);
    run.owner_mut().mark_needs_paint(trip);
    frame(&mut run);
    assert!(
        has_semantics_label(&run, "inside"),
        "and comes back when it paints"
    );
}

/// What stands below a poisoned node has no place in the window until the node paints again,
/// and asking for it does not run the hook that panicked; the node itself has one.
#[test]
fn a_hole_gives_its_subtree_no_place_and_is_not_asked_for_one() {
    let switches = Switches::default();
    let mut run = trip_beside_a_sibling(&switches);
    let (trip, inside) = (run.id("trip"), run.id("inside"));
    let place = |run: &FrameRun, id| run.owner().local_to_global(id, Point::ZERO, None);
    assert_eq!(place(&run, inside), Some(Point::ZERO), "premise: placed");

    switches.effects_armed.set(true);
    run.owner_mut().mark_needs_paint(trip);
    frame(&mut run);
    let asked = switches.effects.get();
    assert_eq!(place(&run, inside), None);
    assert_eq!(switches.effects.get(), asked, "the hook is not run again");
    assert_eq!(place(&run, trip), Some(Point::ZERO));

    switches.effects_armed.set(false);
    run.owner_mut().mark_needs_paint(trip);
    frame(&mut run);
    assert_eq!(place(&run, inside), Some(Point::ZERO));
}

/// A paint-poisoned node lays out as usual: under new constraints it runs its layout and takes
/// its new size, never a stand-in.
///
/// Fails against layout reading the paint poison as its own.
#[test]
fn a_paint_poisoned_node_still_lays_out() {
    let switches = Switches::armed();
    let mut run = trip_beside_a_sibling(&switches);
    let trip = run.id("trip");
    let layouts = switches.layouts();
    run.owner_mut()
        .set_root_constraints(Some(BoxConstraints::tight(Size::new(100.0, 30.0))));
    frame(&mut run);
    assert_eq!(switches.layouts(), layouts + 1, "the node runs its layout");
    assert!(!run.owner().is_layout_poisoned(trip));
    assert_eq!(
        flui_rendering::testing::inspect::box_geometry(run.owner(), trip),
        Some(Size::new(40.0, 30.0)),
        "and takes its new size"
    );
}

/// A frame in which more nodes panic than a take returns keeps the first reports and counts the
/// rest.
///
/// Fails against an unbounded report queue.
#[test]
fn paint_panic_reports_are_bounded_per_take() {
    let panicking = 100;
    let mut row = box_node(Mounted::new(RenderFlex::column()));
    for _ in 0..panicking {
        row = row.child(box_node(Switches::armed().trip()));
    }
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let (root, _) = tree::mount(&mut owner, row);
    owner.set_root_id(Some(root));
    owner.set_root_constraints(Some(BoxConstraints::loose(Size::new(40.0, 10_000.0))));
    let mut scene = SceneHost::new();
    scene
        .run_frame(&mut owner)
        .expect("every panic is contained in its node");
    let taken = owner.take_paint_panics();
    assert_eq!(taken.panics.len(), PAINT_PANIC_REPORT_BOUND);
    assert_eq!(taken.unreported, 84);
    let taken = owner.take_paint_panics();
    assert_eq!(
        (taken.panics.len(), taken.unreported),
        (0, 0),
        "a take empties the queue"
    );
}

/// An 80 by 40 box that paints its one child twice, at its origin and 40 to the right.
#[derive(Debug)]
struct Twice;

impl flui_foundation::inspect::Inspect for Twice {
    fn kind(&self) -> &'static str {
        "Twice"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for Twice {
    type Arity = Variable;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        let constraints = *ctx.constraints();
        for index in 0..ctx.child_count() {
            ctx.layout_child(index, constraints.loosen())?;
        }
        Ok(constraints.constrain(Size::new(80.0, 40.0)))
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Variable>) {
        ctx.paint_child_at(0, Offset::ZERO);
        ctx.paint_child_at(0, Offset::new(40.0, 0.0));
    }
}

/// `Twice -> Trip("trip") -> Labelled("inside")` at 80 by 40, the trip armed: its first pass
/// catches it at the first reach and fills both.
fn trip_painted_twice(switches: &Switches) -> FrameRun {
    let run = RenderTester::mount(
        box_node(Twice).child(
            box_node(switches.trip())
                .label("trip")
                .child(box_node(Labelled("inside"))),
        ),
    )
    .with_size(Size::new(80.0, 40.0))
    .try_run_frame()
    .expect("a paint panic is contained in its node");
    assert_eq!(
        run.draw_list().rects_of(error_fill()),
        [
            Rect::from_ltwh(0.0, 0.0, 40.0, 40.0),
            Rect::from_ltwh(40.0, 0.0, 40.0, 40.0)
        ],
        "premise: a caught node is filled at every reach of its pass"
    );
    assert_eq!(switches.paints(), 1, "premise: and its paint is asked once");
    run
}

/// A poisoned node that paints at the first reach of a pass, its own flags spent there, is
/// painted at the second reach too, and leaves the table: the frame and the table agree.
///
/// Fails against a second reach that reads the table the pass has not committed yet: the
/// second copy is filled while the commit lifts the poison.
#[test]
fn a_poisoned_node_that_paints_is_painted_at_each_reach_of_its_pass() {
    let switches = Switches::armed();
    let mut run = trip_painted_twice(&switches);
    let trip = run.id("trip");

    switches.arm(false);
    run.owner_mut().mark_needs_paint(trip);
    frame(&mut run);
    assert_eq!(switches.paints(), 3, "painted at both reaches");
    let drawn = run.draw_list();
    assert_eq!(drawn.rects_of(error_fill()), [], "neither copy is filled");
    assert_eq!(drawn.rects_of(Color::GREEN).len(), 2, "both copies drawn");
    assert_eq!(drawn.rects_of(Color::BLUE).len(), 2, "with their subtrees");
    assert!(!run.owner().is_paint_poisoned(trip));
}

/// A poisoned node that paints at the first reach of a pass and panics at the second stays
/// poisoned, reports nothing new, and is filled where it panicked.
///
/// Fails against a commit that lifts the poison of every node that painted once in the pass.
#[test]
fn a_poisoned_node_that_paints_then_panics_in_one_pass_stays_poisoned() {
    let switches = Switches::armed();
    let mut run = trip_painted_twice(&switches);
    let trip = run.id("trip");

    switches.arm(false);
    switches.fails_after.set(Some(switches.paints() + 1));
    run.owner_mut().mark_needs_paint(trip);
    frame(&mut run);
    assert_eq!(switches.paints(), 3, "painted at both reaches");
    let drawn = run.draw_list();
    assert_eq!(
        drawn.rects_of(error_fill()),
        [Rect::from_ltwh(40.0, 0.0, 40.0, 40.0)],
        "the reach that panicked is filled"
    );
    assert_eq!(
        drawn.rects_of(Color::GREEN),
        [Rect::from_ltwh(0.0, 0.0, 40.0, 40.0)],
        "the one that painted is drawn"
    );
    assert!(run.owner().is_paint_poisoned(trip), "it stays poisoned");
    assert_eq!(run.paint_panics().len(), 1, "within the streak reported");
}

/// The order a pass that unwinds leaves to its retry: rows for a node caught before the unwind,
/// still failing or painting at the retry, and for a poisoned node that painted before the
/// unwind, whose own mark the unwound pass spent.
///
/// Fails against a pass that commits before it unwinds (a report, or a poison, from the pass
/// that unwound) and against a retry that reads the spent flags of a poisoned node: it is filled
/// at the retry and stays poisoned.
#[test]
fn a_pass_that_unwinds_after_its_walk_leaves_the_retry_whole() {
    // Each row: its name, whether the trip is poisoned before, armed in the unwound pass, armed
    // at the retry, and the reports the retry takes.
    let rows = [
        ("caught, then caught again", false, true, true, 1),
        ("caught, then painted", false, true, false, 0),
        ("painted out of the poison", true, false, false, 0),
    ];
    for (row, poisoned, armed, armed_at_retry, reports) in rows {
        let switches = Switches::default();
        let mut run = trip_beside_a_sibling(&switches);
        let trip = run.id("trip");
        if poisoned {
            switches.arm(true);
            run.owner_mut().mark_needs_paint(trip);
            frame(&mut run);
            let _ = run.owner_mut().take_paint_panics();
        }
        let before = run.paint_panics().len();

        switches.arm(armed);
        run.owner_mut().mark_needs_paint(trip);
        let paints = switches.paints();
        flui_rendering::testing::unwind::unwinds_under(
            flui_rendering::testing::unwind::PATCH_STAGED,
            || run.try_pump(),
        );
        assert_eq!(switches.paints(), paints + 1, "{row}: the walk reached it");
        assert_eq!(
            run.owner_mut().take_paint_panics().panics.len(),
            0,
            "{row}: a pass that unwound reports nothing"
        );
        assert_eq!(
            run.owner().is_paint_poisoned(trip),
            poisoned,
            "{row}: nor changes the table"
        );

        switches.arm(armed_at_retry);
        frame(&mut run);
        assert_eq!(switches.paints(), paints + 2, "{row}: the retry paints it");
        assert_eq!(
            run.paint_panics().len() - before,
            reports,
            "{row}: the retry reports"
        );
        assert_eq!(
            run.owner().is_paint_poisoned(trip),
            armed_at_retry,
            "{row}: the table follows the retry"
        );
        assert_eq!(
            run.draw_list().rects_of(error_fill()).len(),
            usize::from(armed_at_retry),
            "{row}: the frame follows it too"
        );
    }
}

/// A pass that unwinds after its commit, in a `tracing` event the residue scan sends for a
/// queued boundary inside the hole, leaves the table and the semantics marks of the nodes that
/// entered it in step: the retry's semantics drop the hole's subtree.
///
/// Fails against marks queued after the code that unwound: the node is poisoned, and its
/// subtree stays in the semantics.
#[test]
fn a_pass_that_unwinds_after_its_commit_keeps_its_semantics_marks() {
    let switches = Switches::default();
    let mut run = RenderTester::mount(
        box_node(Mounted::new(RenderFlex::row()))
            .child(
                box_node(switches.trip()).label("trip").child(
                    box_node(Mounted::new(RenderRepaintBoundary))
                        .label("nested")
                        .child(box_node(Labelled("inside")).label("inside")),
                ),
            )
            .child(box_node(RenderColoredBox::red(20.0, 40.0))),
    )
    .with_size(Size::new(100.0, 40.0))
    .with_semantics_enabled()
    .try_run_frame()
    .expect("the first frame paints");
    let trip = run.id("trip");
    let inside = run.id("inside");
    assert!(has_semantics_label(&run, "inside"), "premise: published");

    switches.arm(true);
    run.owner_mut().mark_needs_paint(trip);
    run.owner_mut().mark_needs_paint(inside);
    flui_rendering::testing::unwind::unwinds_under(
        flui_rendering::testing::unwind::Trigger::Message(
            "run_paint: a dirty node under a render object",
        ),
        || run.try_pump(),
    );
    assert!(
        run.owner().is_paint_poisoned(trip),
        "premise: the pass committed before it unwound"
    );

    frame(&mut run);
    assert!(
        !has_semantics_label(&run, "inside"),
        "the retry's semantics leave the hole's subtree out"
    );
    assert_eq!(run.paint_panics().len(), 1, "the commit's report is kept");
}

/// A repaint boundary inside a hole, queued by its own mark in the pass its node panics in, is
/// left out of the frame, and comes back when the node paints; the residue scan clears its entry
/// as left out on purpose, never as an unreached node.
///
/// Fails against a boundary served alone inside a hole (blue in the frame), and against the
/// residue scan's warning for an entry inside the hole: the subscriber here panics on it.
#[test]
fn a_boundary_inside_a_hole_stays_out_until_its_node_paints() {
    let switches = Switches::default();
    let mut run = RenderTester::mount(
        box_node(Mounted::new(RenderFlex::row()))
            .child(
                box_node(switches.trip()).label("trip").child(
                    box_node(Mounted::new(RenderRepaintBoundary))
                        .child(box_node(Labelled("inside")).label("inside")),
                ),
            )
            .child(box_node(RenderColoredBox::red(20.0, 40.0))),
    )
    .with_size(Size::new(100.0, 40.0))
    .try_run_frame()
    .expect("the first frame paints");
    let trip = run.id("trip");
    let inside = run.id("inside");
    assert_eq!(run.draw_list().rects_of(Color::BLUE).len(), 1, "premise");

    switches.arm(true);
    run.owner_mut().mark_needs_paint(trip);
    run.owner_mut().mark_needs_paint(inside);
    flui_rendering::testing::unwind::panics_once_under(
        flui_rendering::testing::unwind::Trigger::Event {
            target: "flui_rendering::pipeline::owner::paint",
            level: tracing::Level::WARN,
        },
        || frame(&mut run),
    );
    let drawn = run.draw_list();
    assert_eq!(drawn.rects_of(Color::BLUE), [], "the boundary is left out");
    assert_eq!(
        drawn.rects_of(error_fill()),
        [Rect::from_ltwh(0.0, 0.0, 40.0, 40.0)],
        "the hole is filled"
    );

    switches.arm(false);
    run.owner_mut().mark_needs_paint(trip);
    frame(&mut run);
    assert_eq!(
        run.draw_list().rects_of(Color::BLUE),
        [Rect::from_ltwh(0.0, 0.0, 20.0, 20.0)],
        "the boundary comes back with its node"
    );
}

/// A sliver whose paint panicked hits as a box does: a point over its child hits none of its
/// children, and the child is hit again once the sliver paints.
///
/// Fails against a sliver hit walk that ignores the poison: the invisible child is hit.
#[test]
fn a_sliver_hole_hits_none_of_its_children() {
    let switches = Switches::default();
    let mut run = RenderTester::mount(
        box_node(RenderViewport::with_offset(
            AxisDirection::TopToBottom,
            AxisDirection::LeftToRight,
            ScrollPosition::fixed(0.0),
        ))
        .child(
            sliver_node(TripAdapter {
                switches: switches.clone(),
            })
            .label("sliver")
            .child(box_node(Labelled("inside")).label("inside")),
        ),
    )
    .with_size(Size::new(100.0, 100.0))
    .try_run_frame()
    .expect("the first frame paints");
    let sliver = run.id("sliver");
    let inside = run.id("inside");
    assert!(
        run.hit(5.0, 5.0).contains(&inside),
        "premise: the child is hit"
    );

    switches.arm(true);
    run.owner_mut().mark_needs_paint(sliver);
    frame(&mut run);
    assert!(run.owner().is_paint_poisoned(sliver), "premise: poisoned");
    let hit = run.hit(5.0, 5.0);
    assert!(!hit.contains(&inside), "its child is not hit: {hit:?}");

    switches.arm(false);
    run.owner_mut().mark_needs_paint(sliver);
    frame(&mut run);
    assert!(
        run.hit(5.0, 5.0).contains(&inside),
        "the child is hit after recovery"
    );
}

/// A box whose paint panics at no area draws no fill, and its frame is presented with the
/// report.
///
/// Fails against a fill recorded for an empty box.
#[test]
fn a_paint_panic_at_no_area_draws_no_fill() {
    let switches = Switches::armed();
    let run = RenderTester::mount(box_node(switches.trip()))
        .with_size(Size::ZERO)
        .try_run_frame()
        .expect("a paint panic is contained in its node");
    assert_eq!(run.draw_list().rects(), [], "nothing is drawn");
    assert_eq!(run.paint_panics().len(), 1, "the panic is reported");
}

/// Reports committed by passes between two takes keep the first sixteen and count the rest,
/// whichever pass made them.
///
/// Fails against a queue bounded only within a pass.
#[test]
fn paint_panic_reports_are_bounded_across_passes() {
    let first = Switches::armed();
    let second = Switches::default();
    let mut column = box_node(Mounted::new(RenderFlex::column()));
    for index in 0..20 {
        let switches = if index < 10 { &first } else { &second };
        column = column.child(box_node(switches.trip()));
    }
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let (root, _) = tree::mount(&mut owner, column);
    owner.set_root_id(Some(root));
    owner.set_root_constraints(Some(BoxConstraints::loose(Size::new(40.0, 10_000.0))));
    let mut scene = SceneHost::new();
    scene.run_frame(&mut owner).expect("contained");

    // The ten poisoned ones are filled without a report, and the ten that are painted again now
    // panic for the first time.
    second.arm(true);
    let trips = owner.render_tree().children(root).to_vec();
    for trip in &trips[10..] {
        owner.mark_needs_paint(*trip);
    }
    scene.run_frame(&mut owner).expect("contained");
    let taken = owner.take_paint_panics();
    assert_eq!(
        (taken.panics.len(), taken.unreported),
        (PAINT_PANIC_REPORT_BOUND, 4)
    );
}

/// A box that paints its one child under a sliver's paint, panicking while its switches are
/// armed, and hits its child where it stands.
#[derive(Debug)]
struct TripAdapter {
    switches: Switches,
}

impl flui_foundation::inspect::Inspect for TripAdapter {
    fn kind(&self) -> &'static str {
        "TripAdapter"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderSliver for TripAdapter {
    type Arity = flui_foundation::Single;
    type ParentData = SliverPhysicalParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Self::Arity, Self::ParentData>,
    ) -> flui_rendering::RenderResult<SliverGeometry> {
        let constraints = *ctx.constraints();
        let child = ctx.layout_box_child(0, constraints.unbounded_main_axis_box_constraints())?;
        let paint = child.height.min(constraints.remaining_paint_extent);
        ctx.position_child(0, Offset::ZERO);
        Ok(SliverGeometry::new(child.height, paint, 0.0))
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Self::Arity>) {
        bump(&self.switches.paints);
        assert!(!self.switches.armed.get(), "TripAdapter: armed");
        ctx.paint_child();
    }

    fn hit_test(
        &self,
        ctx: &mut flui_rendering::context::SliverHitTestContext<'_, Self::Arity, Self::ParentData>,
    ) -> bool {
        ctx.hit_test_child_at_layout_offset(0)
    }
}

/// An annotation whose destructor panics.
#[derive(Debug)]
struct PanicsOnDrop;

impl Drop for PanicsOnDrop {
    fn drop(&mut self) {
        panic!("PanicsOnDrop: dropped");
    }
}

/// A 40 by 40 leaf that annotates its box with a [`PanicsOnDrop`], then panics inside the
/// annotation: what it recorded holds the annotation when the walk catches the panic.
#[derive(Debug)]
struct DropsBadly;

impl flui_foundation::inspect::Inspect for DropsBadly {
    fn kind(&self) -> &'static str {
        "DropsBadly"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for DropsBadly {
    type Arity = flui_foundation::Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, flui_foundation::Leaf, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok(ctx.constraints().constrain(Size::new(40.0, 40.0)))
    }

    fn paint(&self, ctx: &mut PaintContext<'_, flui_foundation::Leaf>) {
        ctx.with_annotated_region(
            flui_layer::AnnotationValue::new(std::sync::Arc::new(PanicsOnDrop)),
            |_| panic!("DropsBadly: paint"),
        );
    }
}

/// What a node recorded before its paint panicked drops with what the frame releases, once the
/// pass has committed the panic: a destructor that panics there reaches the host as one of a
/// content the scene replaced does, and the node is filled, poisoned and reported with its
/// paint's panic all the same.
///
/// Fails against a walk that drops the recording itself: the destructor's panic takes the place
/// of the paint's, or nobody is told of it.
#[test]
fn a_recording_whose_destructor_panics_keeps_the_paints_panic() {
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let (drops, _) = tree::mount(&mut owner, box_node(DropsBadly));
    owner.set_root_id(Some(drops));
    owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(40.0, 40.0))));
    let mut scene = SceneHost::new();
    let released = flui_foundation::panic::catch(|| scene.run_frame(&mut owner))
        .expect_err("the annotation is dropped by the frame");
    assert_eq!(released.text(), Some("PanicsOnDrop: dropped"));
    assert!(owner.is_paint_poisoned(drops));
    let reports = owner.take_paint_panics().panics;
    let [panic] = reports.as_slice() else {
        panic!("one report, got {reports:?}");
    };
    assert_eq!(panic.payload_text.as_deref(), Some("DropsBadly: paint"));

    let shown = DrawList::of_scene(Some(scene.version()), |_| true);
    assert_eq!(
        shown.rects_of(error_fill()),
        [Rect::from_ltwh(0.0, 0.0, 40.0, 40.0)]
    );
}

/// Two nodes whose recordings both panic as they drop are each filled and reported, and the
/// frame reports the first destructor's panic: the second is not met by the first's unwinding,
/// which aborts the process.
#[test]
fn two_recordings_whose_destructors_panic_are_each_let_go_of() {
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let row = box_node(Mounted::new(flui_objects::RenderFlex::row()))
        .child(box_node(DropsBadly))
        .child(box_node(DropsBadly));
    let (row, _) = tree::mount(&mut owner, row);
    owner.set_root_id(Some(row));
    owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(80.0, 40.0))));
    let mut scene = SceneHost::new();
    let released = flui_foundation::panic::catch(|| scene.run_frame(&mut owner))
        .expect_err("the annotations are dropped by the frame");
    assert_eq!(released.text(), Some("PanicsOnDrop: dropped"));
    let reports = owner.take_paint_panics().panics;
    let payloads: Vec<_> = reports
        .iter()
        .map(|panic| panic.payload_text.as_deref())
        .collect();
    assert_eq!(payloads, [Some("DropsBadly: paint"); 2]);
    let shown = DrawList::of_scene(Some(scene.version()), |_| true);
    assert_eq!(
        shown.rects_of(error_fill()),
        [
            Rect::from_ltwh(0.0, 0.0, 40.0, 40.0),
            Rect::from_ltwh(40.0, 0.0, 40.0, 40.0),
        ]
    );
}

/// Every runner that paints without a `try_` form panics on a frame in which a render object's
/// paint panicked, naming it: one row per runner. The `try_` forms keep the report in the run.
///
/// Fails against a runner that paints and leaves the report in the owner: the test passes over
/// a node that drew nothing but its fill.
#[test]
fn every_runner_without_a_try_form_refuses_a_paint_panic() {
    type Runner = fn(Switches);
    let rows: [(&str, Runner); 6] = [
        ("run_frame", |switches| {
            let _ = RenderTester::mount(box_node(switches.trip())).run_frame();
        }),
        ("run_to_paint", |switches| {
            let _ = RenderTester::mount(box_node(switches.trip())).run_to_paint();
        }),
        ("run_to_semantics", |switches| {
            let _ = RenderTester::mount(box_node(switches.trip())).run_to_semantics();
        }),
        ("pump", |switches| {
            switches.arm(false);
            let mut run = RenderTester::mount(box_node(switches.trip())).run_frame();
            switches.arm(true);
            let root = run.root();
            run.owner_mut().mark_needs_paint(root);
            let _ = run.pump();
        }),
        ("run_frame_again", |switches| {
            switches.arm(false);
            let mut run = RenderTester::mount(box_node(switches.trip())).run_frame();
            switches.arm(true);
            let root = run.root();
            run.owner_mut().mark_needs_paint(root);
            let _ = run.run_frame_again();
        }),
        ("edit_and_run_again", |switches| {
            switches.arm(false);
            let run = RenderTester::mount(box_node(switches.trip())).run_to_semantics();
            switches.arm(true);
            let root = run.root();
            let _ = run.edit_and_run_again::<Trip>(root, |_| {});
        }),
    ];
    for (row, runner) in rows {
        let refused = flui_foundation::panic::catch(|| runner(Switches::armed()));
        let Err(refused) = refused else {
            panic!("{row}: a paint panic passes");
        };
        let text = refused.text().unwrap_or_default();
        assert!(
            text.contains("a render object's paint panicked") && text.contains("Trip: armed"),
            "{row}: {text}"
        );
    }
}

/// A frame that fails after its paint committed keeps the paint's reports in the run that
/// failed: a later frame of the run is not charged with them.
///
/// Fails against a run that takes the reports only from a frame that succeeds.
#[test]
fn a_failed_frame_keeps_its_paint_panics_in_its_run() {
    let switches = Switches::default();
    let refused = Rc::new(Cell::new(false));
    let mut run = RenderTester::mount(
        box_node(Mounted::new(RenderFlex::row()))
            .child(box_node(switches.trip()).label("trip"))
            .child(
                box_node(Refusable {
                    refused: Rc::clone(&refused),
                })
                .label("refusable"),
            ),
    )
    .with_size(Size::new(100.0, 40.0))
    .with_semantics_enabled()
    .try_run_frame()
    .expect("the first frame succeeds");
    let trip = run.id("trip");
    let refusable = run.id("refusable");

    switches.arm(true);
    refused.set(true);
    run.owner_mut().mark_needs_paint(trip);
    run.owner_mut().mark_needs_semantics(refusable);
    let failed = run.try_pump();
    assert!(
        failed.is_err(),
        "premise: the semantics pass fails the frame"
    );
    assert_eq!(
        run.paint_panics().len(),
        1,
        "the failed frame's paint panic is in its run"
    );

    refused.set(false);
    run.owner_mut().mark_needs_semantics(refusable);
    let before = run.paint_panics().len();
    let _ = run.pump();
    assert_eq!(run.paint_panics().len(), before, "the next frame adds none");
}

/// A 20 by 20 leaf that lists one semantics region twice while `refused` is set, which the pass
/// refuses.
#[derive(Debug)]
struct Refusable {
    refused: Rc<Cell<bool>>,
}

impl flui_foundation::inspect::Inspect for Refusable {
    fn kind(&self) -> &'static str {
        "Refusable"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for Refusable {
    type Arity = flui_foundation::Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, flui_foundation::Leaf, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok(ctx.constraints().constrain(Size::new(20.0, 20.0)))
    }

    fn paint(&self, _ctx: &mut PaintContext<'_, flui_foundation::Leaf>) {}

    fn semantics_regions(&self, _size: Size) -> flui_semantics::SemanticsRegions {
        let region = flui_semantics::SemanticsRegion::new(
            flui_semantics::SemanticsRegionKey(1),
            Rect::from_ltwh(0.0, 0.0, 20.0, 20.0),
            flui_semantics::SemanticsConfiguration::new(),
        );
        flui_semantics::SemanticsRegions {
            before_children: vec![region; if self.refused.get() { 2 } else { 1 }],
            ..Default::default()
        }
    }
}

/// A poisoned node that leaves the tree leaves the table with its subtree, and the frame after
/// draws no fill of it.
///
/// Fails against a removal that keeps the node's entry: the table holds an id no node has.
#[test]
fn a_removed_poisoned_node_leaves_the_table() {
    let switches = Switches::armed();
    let mut run = trip_beside_a_sibling(&switches);
    let trip = run.id("trip");
    assert!(run.owner().is_paint_poisoned(trip), "premise: poisoned");

    assert_eq!(run.owner_mut().remove_render_object(trip), 2);
    assert!(
        !run.owner().is_paint_poisoned(trip),
        "evicted with its node"
    );
    frame(&mut run);
    assert_eq!(run.draw_list().rects_of(error_fill()), [], "and not drawn");
}

/// A paint panic's report names where the paint panicked, in a debug build whose process
/// records where panics are raised (ADR-0537), and nowhere in a release build.
///
/// Fails against a paint catch that drops the location it caught with the payload.
#[test]
fn a_paint_panic_report_names_where_it_was_raised() {
    flui_foundation::panic::location::install_hook();
    let switches = Switches::armed();
    let run = trip_beside_a_sibling(&switches);
    let [panic] = run.paint_panics() else {
        panic!("one report, got {:?}", run.paint_panics());
    };
    let raised_at = panic
        .panic_location
        .as_ref()
        .map(|at| (at.file(), at.line()));
    let expected = cfg!(debug_assertions).then_some((file!(), TRIP_ARMED_LINE));
    assert_eq!(raised_at, expected);
}
