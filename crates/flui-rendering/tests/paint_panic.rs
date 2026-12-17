//! A render object whose paint panics is left out of its frame (ADR-0478): the walk fills its
//! box with `error_fill`, leaves its subtree out of the picture, the hit test and the semantics,
//! and goes on; the node is poisoned until its own invalidation, and the owner reports it once
//! per streak, bounded per take.

use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

use flui_foundation::geometry::{Rect, Size};
use flui_foundation::{RenderId, Variable};
use flui_objects::{RenderColoredBox, RenderFlex, RenderRepaintBoundary, RenderViewport};
use flui_painting::paint::Paint;
use flui_painting::styling::Color;
use flui_rendering::{
    constraints::{AxisDirection, BoxConstraints, SliverGeometry},
    context::{BoxHitTestContext, BoxLayoutContext, PaintContext, SliverLayoutContext},
    error::error_fill,
    parent_data::{BoxParentData, SliverPhysicalParentData},
    pipeline::{PAINT_PANIC_REPORT_BOUND, PaintPanicSite, PipelineOwner},
    testing::{FrameRun, Probe, RenderTester, SceneHost, box_node, sliver_node, tree},
    traits::{PaintEffects, PaintOpacity, RenderBox, RenderSliver},
    view::ScrollPosition,
};

/// What a test sets on a [`Trip`] and reads back from it.
#[derive(Clone, Default)]
struct Switches {
    /// While set, `paint` panics.
    armed: Arc<AtomicBool>,
    /// While set, `paint_effects` panics.
    effects_armed: Arc<AtomicBool>,
    /// The paints asked of the node, the panicking ones included.
    paints: Arc<AtomicUsize>,
    /// The effect descriptors asked of the node, the panicking ones included.
    effects: Arc<AtomicUsize>,
    /// The layouts the node ran.
    layouts: Arc<AtomicUsize>,
}

impl Switches {
    fn armed() -> Self {
        let switches = Self::default();
        switches.arm(true);
        switches
    }

    fn arm(&self, armed: bool) {
        self.armed.store(armed, Ordering::SeqCst);
    }

    fn paints(&self) -> usize {
        self.paints.load(Ordering::SeqCst)
    }

    fn layouts(&self) -> usize {
        self.layouts.load(Ordering::SeqCst)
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
        self.switches.layouts.fetch_add(1, Ordering::SeqCst);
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

    fn paint_effects(&self, _size: Size) -> PaintEffects {
        self.switches.effects.fetch_add(1, Ordering::SeqCst);
        assert!(
            !self.switches.effects_armed.load(Ordering::SeqCst),
            "Trip: effects armed"
        );
        self.opacity.map_or(PaintEffects::NONE, |opacity| {
            PaintEffects::NONE.with_opacity(PaintOpacity::new(opacity))
        })
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Variable>) {
        self.switches.paints.fetch_add(1, Ordering::SeqCst);
        let size = ctx.size();
        ctx.canvas().draw_rect(
            Rect::from_origin_size(flui_foundation::geometry::Point::ZERO, size),
            &Paint::fill(Color::GREEN),
        );
        // Drawn before the panic, so a fill that keeps what the paint recorded shows green.
        assert!(!self.switches.armed.load(Ordering::SeqCst), "Trip: armed");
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

/// A sliver 30 deep along its axis, across the whole cross extent, whose paint panics while its
/// switches are armed.
#[derive(Debug)]
struct TripSliver {
    switches: Switches,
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
        Ok(SliverGeometry::new(30.0, paint, 0.0))
    }

    fn paint(&self, _ctx: &mut PaintContext<'_, Self::Arity>) {
        self.switches.paints.fetch_add(1, Ordering::SeqCst);
        assert!(
            !self.switches.armed.load(Ordering::SeqCst),
            "TripSliver: armed"
        );
    }
}

/// `Flex(row) -> [Trip("trip") -> Labelled("inside"), RenderColoredBox("sibling"), RenderColoredBox]`
/// at 100 by 40:
/// the trip at the origin, 40 by 40, its child at its origin, the two siblings 20 by 40 after it.
fn trip_beside_a_sibling(switches: &Switches) -> FrameRun {
    RenderTester::mount(
        box_node(RenderFlex::row())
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
/// one row per direction.
///
/// Fails against a walk that fails the frame on a paint panic, keeps what the paint recorded
/// before it panicked (green), paints the subtree, or places a sliver's fill at its scroll-start
/// side under a reversed axis.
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
            Rect::from_ltwh(0.0, 0.0, 100.0, 30.0),
        ),
        (
            AxisDirection::BottomToTop,
            Rect::from_ltwh(0.0, 70.0, 100.0, 30.0),
        ),
        (
            AxisDirection::LeftToRight,
            Rect::from_ltwh(0.0, 0.0, 30.0, 100.0),
        ),
        (
            AxisDirection::RightToLeft,
            Rect::from_ltwh(70.0, 0.0, 30.0, 100.0),
        ),
    ];
    for (axis, filled) in cases {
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
            .child(sliver_node(TripSliver { switches }).label("sliver")),
        )
        .with_size(Size::new(100.0, 100.0))
        .try_run_frame()
        .expect("a sliver's paint panic is contained in its node");
        assert_eq!(
            run.draw_list().rects_of(error_fill()),
            [filled],
            "{axis:?}: the sliver's fill covers its paint extent from its leading edge"
        );
        assert_eq!(run.paint_panics().len(), 1, "{axis:?}");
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
                run.owner_mut().adopt_render_child(to, trip);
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
            box_node(RenderFlex::row())
                .child(
                    box_node(RenderFlex::row())
                        .label("first")
                        .child(box_node(switches.trip_with_opacity(0.5)).label("trip")),
                )
                .child(box_node(RenderFlex::row()).label("second"))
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
        box_node(RenderRepaintBoundary::new()).child(
            box_node(RenderFlex::row())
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

    switches.effects_armed.store(true, Ordering::SeqCst);
    let effects = switches.effects.load(Ordering::SeqCst);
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
        switches.effects.load(Ordering::SeqCst) - effects,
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
        box_node(RenderRepaintBoundary::new()).child(
            box_node(RenderRepaintBoundary::new()).child(
                box_node(RenderRepaintBoundary::new()).child(
                    box_node(RenderFlex::row())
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
    let mut row = box_node(RenderFlex::column());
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
