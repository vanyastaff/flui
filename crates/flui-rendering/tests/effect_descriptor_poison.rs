//! A panic while building a node's own paint-effects descriptor, in `paint_effects` itself or
//! in the walk's resolution of a `PaintClip::PathTarget` it reports, is contained in the node as
//! a panic in its paint is (ADR-0478): the frame commits with the node's box filled and its
//! subtree left out, the owner reports it once, and a node the paint walk gates out before
//! painting never builds a descriptor it will not use.

use std::cell::Cell;
use std::rc::Rc;

use flui_foundation::RenderId;
use flui_foundation::geometry::Size;
use flui_interaction::pointer::{InteractionLane, PathClipTarget};
use flui_objects::{RenderColoredBox, RenderFlex, RenderRepaintBoundary};
use flui_painting::paint::{Clip, Path};
use flui_rendering::layout::Mounted;
use flui_rendering::{
    constraints::BoxConstraints,
    pipeline::{PaintPanicSite, PipelineOwner},
    testing::{
        Probe, RenderTester, SceneHost, box_node, edit_render_object, inspect::opacity_alphas, tree,
    },
};

/// A `Single`-arity proxy whose `paint_effects` panics while `armed`, for
/// tests that poison through a descriptor build.
///
/// `skip_paint` gates the walk out before `paint_effects` runs at all.
/// `clip` is resolved by the walk once `paint_effects` has answered, after the opacity.
#[derive(Debug)]
struct PoisonedDescriptor {
    armed: Rc<Cell<bool>>,
    calls: Rc<Cell<usize>>,
    alpha: u8,
    skip_paint: bool,
    clip: Option<PathClipTarget>,
}

impl flui_foundation::inspect::Inspect for PoisonedDescriptor {
    fn kind(&self) -> &'static str {
        "PoisonedDescriptor"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl flui_rendering::traits::RenderBox for PoisonedDescriptor {
    type Arity = flui_foundation::Single;
    type ParentData = flui_rendering::parent_data::BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut flui_rendering::context::BoxLayoutContext<
            '_,
            flui_foundation::Single,
            flui_rendering::parent_data::BoxParentData,
        >,
    ) -> flui_rendering::RenderResult<Size> {
        Ok({
            let constraints = *ctx.constraints();
            if ctx.child_count() > 0 {
                ctx.layout_child(0, constraints)?
            } else {
                constraints.smallest()
            }
        })
    }

    flui_rendering::forward_single_child_box_queries!();

    fn hit_test(
        &self,
        _ctx: &mut flui_rendering::context::BoxHitTestContext<
            '_,
            flui_foundation::Single,
            flui_rendering::parent_data::BoxParentData,
        >,
    ) -> bool {
        false
    }

    fn skip_paint(&self, _: Size) -> bool {
        self.skip_paint
    }

    fn paint_effects(&self, size: Size) -> Option<flui_rendering::traits::PaintEffects> {
        self.calls.set(self.calls.get() + 1);
        assert!(
            !self.armed.get(),
            "PoisonedDescriptor: armed, poisoning descriptor build on purpose",
        );
        let mut effects = flui_rendering::traits::PaintEffects::NONE.with_opacity(
            flui_rendering::traits::PaintOpacity::new(f64::from(self.alpha) / 255.0),
        );
        effects.clip =
            self.clip
                .clone()
                .map(|target| flui_rendering::traits::PaintClip::PathTarget {
                    target,
                    size,
                    behavior: Clip::AntiAlias,
                });
        Some(effects)
    }
}

/// Mounts a [`PoisonedDescriptor`] as `RenderFlex(row) ->
/// RenderRepaintBoundary -> PoisonedDescriptor("fx") -> RenderColoredBox`,
/// tight at 200x200, and returns the owner (still at frame 0, `run_frame`
/// not yet called) plus `fx`'s id.
fn mount(
    armed: Rc<Cell<bool>>,
    calls: Rc<Cell<usize>>,
    alpha: u8,
    skip_paint: bool,
) -> (PipelineOwner, RenderId) {
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let (root_id, registry) = tree::mount(
        &mut owner,
        box_node(Mounted::new(RenderFlex::row())).child(
            box_node(Mounted::new(RenderRepaintBoundary)).child(
                box_node(PoisonedDescriptor {
                    armed,
                    calls,
                    alpha,
                    skip_paint,
                    clip: None,
                })
                .label("fx")
                .child(box_node(RenderColoredBox::red(20.0, 20.0))),
            ),
        ),
    );
    owner.set_root_id(Some(root_id));
    owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(200.0, 200.0))));
    let fx = registry.get("fx").expect("fx is labelled");
    (owner, fx)
}

/// A panic while building the descriptor of an ordinary repaint is contained in the node: the
/// frame commits without the node's opacity and without its child, the descriptor runs once,
/// one report names the node at the paint site, and the paint mark that follows the fix paints
/// it again.
#[test]
pub(crate) fn a_panicking_descriptor_under_a_repaint_fills_its_box_once() {
    let armed = Rc::new(Cell::new(false));
    let calls = Rc::new(Cell::new(0));
    let (mut owner, fx) = mount(Rc::clone(&armed), Rc::clone(&calls), 128, false);

    let mut scene = SceneHost::new();
    let result = scene.run_frame(&mut owner);
    result.expect("first frame paints cleanly");
    let calls_before_arm = calls.get();

    edit_render_object::<PoisonedDescriptor, _>(&mut owner, fx, |object| {
        object.armed.set(true);
    });
    owner.mark_needs_paint(fx);

    let tree = scene
        .run_frame(&mut owner)
        .expect("a descriptor's panic is contained in its node")
        .expect("the frame paints the fill");
    assert_eq!(
        opacity_alphas(&tree),
        Vec::<f64>::new(),
        "the filled node draws without its effects"
    );
    let taken = owner.take_paint_panics();
    assert_eq!(taken.panics.len(), 1, "one report: {taken:?}");
    assert_eq!(taken.panics[0].render_id, fx);
    assert_eq!(taken.panics[0].render_object, "PoisonedDescriptor");
    assert_eq!(
        taken.panics[0].site,
        PaintPanicSite::Paint,
        "a panic while recording an ordinary repaint's own effect layers is a paint panic, \
         not a layer update's",
    );
    let shown = owner.presented_nodes(flui_layer::TrackTime::REST);
    let filled = shown.last().expect("the window shows the fill");
    assert_eq!(
        (filled.id, filled.opacity),
        (fx, 1.0),
        "what the frame shows is the node's box, without its effects or its child: {shown:?}"
    );
    assert_eq!(
        calls.get() - calls_before_arm,
        1,
        "the panicking descriptor runs exactly once in the pass",
    );

    edit_render_object::<PoisonedDescriptor, _>(&mut owner, fx, |object| {
        object.armed.set(false);
    });
    owner.mark_needs_paint(fx);
    let result = scene.run_frame(&mut owner);
    let tree = result
        .expect("the retry paints cleanly")
        .expect("the retry produces a layer tree");
    assert!(owner.take_paint_panics().panics.is_empty());
    drop(owner);

    assert_eq!(
        opacity_alphas(&tree)
            .iter()
            .map(|a| (a * 100.0).round())
            .collect::<Vec<f64>>(),
        [50.0],
        "the fixed node's paint is an ordinary repaint",
    );
}

/// A frame that unwinds out of the pipeline painted nothing, so the run reads it empty: no
/// opacity, no picture, not painted, instead of the layers of the frame before it.
#[test]
pub(crate) fn a_frame_that_unwinds_reads_as_a_frame_that_painted_nothing() {
    let mut run = RenderTester::mount(
        box_node(Mounted::new(RenderFlex::row())).child(
            box_node(Mounted::new(RenderRepaintBoundary)).child(
                box_node(PoisonedDescriptor {
                    armed: Rc::new(Cell::new(false)),
                    calls: Rc::new(Cell::new(0)),
                    alpha: 128,
                    skip_paint: false,
                    clip: None,
                })
                .label("fx")
                .child(box_node(RenderColoredBox::red(20.0, 20.0))),
            ),
        ),
    )
    .with_constraints(BoxConstraints::tight(Size::new(200.0, 200.0)))
    .run_frame();
    let fx = run.id("fx");
    assert_eq!(
        run.paint()
            .opacities()
            .iter()
            .map(|a| (a * 100.0).round())
            .collect::<Vec<f64>>(),
        [50.0],
        "precondition: the first frame composites the descriptor's opacity",
    );
    assert_eq!(run.paint().pictures(), 1, "precondition: the box paints");

    run.mark_needs_paint(fx);
    flui_rendering::testing::unwind::unwinds_under(
        flui_rendering::testing::unwind::PATCH_STAGED,
        || run.try_pump(),
    );

    assert_eq!(run.paint().opacities(), Vec::<f64>::new());
    assert_eq!(run.paint().pictures(), 0);
    assert!(
        !run.painted(),
        "the frame that unwound produced no layer tree"
    );
}

/// A clipper that panics as the walk resolves its path takes the node's opacity, resolved
/// before it, with it: the node is filled without its effects, and the sibling painted next
/// draws under none.
///
/// Fails when what the node resolved is kept: the sibling's paint starts with that opacity.
#[test]
pub(crate) fn a_clipper_that_panics_leaves_no_effect_to_the_next_node() {
    let lane = InteractionLane::try_new().expect("an interaction lane");
    let handle = lane.dispatch_handle();
    lane.enter(|| {
        let clipper = |_: Size| -> Path { panic!("this clipper cannot answer") };
        let target = handle
            .register_path_clipper(clipper)
            .expect("a clipper's target");
        let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
        let (root, registry) = tree::mount(
            &mut owner,
            box_node(Mounted::new(RenderFlex::row()))
                .child(
                    box_node(PoisonedDescriptor {
                        armed: Rc::new(Cell::new(false)),
                        calls: Rc::new(Cell::new(0)),
                        alpha: 128,
                        skip_paint: false,
                        clip: Some(target),
                    })
                    .label("fx")
                    .child(box_node(RenderColoredBox::red(20.0, 20.0))),
                )
                .child(box_node(RenderColoredBox::red(20.0, 20.0))),
        );
        owner.set_root_id(Some(root));
        owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(200.0, 200.0))));
        let tree = SceneHost::new()
            .run_frame(&mut owner)
            .expect("a clipper's panic is contained in its node")
            .expect("the frame paints the fill and the sibling");
        assert_eq!(opacity_alphas(&tree), Vec::<f64>::new());
        let taken = owner.take_paint_panics();
        assert_eq!(taken.panics.len(), 1, "one report: {taken:?}");
        assert_eq!(Some(taken.panics[0].render_id), registry.get("fx"));
    });
}
