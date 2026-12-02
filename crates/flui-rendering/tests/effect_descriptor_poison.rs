//! A panic while building a node's own paint-effects descriptor -- in
//! `paint_effects` itself, or in the walk's resolution of a
//! `PaintClip::PathTarget` it reports -- poisons the frame rather than
//! propagating raw: `RenderError::Poisoned` carries a `PoisonPhase` that
//! tells the poison points apart (an ordinary repaint vs. a
//! composited-layer-update patch), and a node the paint walk gates out
//! before painting never builds a descriptor it will not use.

use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

use flui_foundation::RenderId;
use flui_foundation::geometry::Size;
use flui_objects::{RenderColoredBox, RenderFlex, RenderRepaintBoundary};
use flui_rendering::{
    constraints::BoxConstraints,
    error::PoisonPhase,
    pipeline::PipelineOwner,
    testing::{
        Probe, RenderTester, SceneHost, box_node, edit_render_object, inspect::opacity_alphas, tree,
    },
};

/// A `Single`-arity proxy whose `paint_effects` panics while `armed`, for
/// tests that poison through a descriptor build.
///
/// `skip_paint` gates the walk out before `paint_effects` runs at all.
#[derive(Debug)]
struct PoisonedDescriptor {
    armed: Arc<AtomicBool>,
    calls: Arc<AtomicUsize>,
    alpha: u8,
    skip_paint: bool,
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

    fn skip_paint(&self) -> bool {
        self.skip_paint
    }

    fn paint_effects(&self, _size: Size) -> flui_rendering::traits::PaintEffects {
        self.calls.fetch_add(1, Ordering::Relaxed);
        assert!(
            !self.armed.load(Ordering::Relaxed),
            "PoisonedDescriptor: armed, poisoning descriptor build on purpose",
        );
        flui_rendering::traits::PaintEffects::NONE.with_opacity(
            flui_rendering::traits::PaintOpacity::new(f64::from(self.alpha) / 255.0),
        )
    }
}

/// Mounts a [`PoisonedDescriptor`] as `RenderFlex(row) ->
/// RenderRepaintBoundary -> PoisonedDescriptor("fx") -> RenderColoredBox`,
/// tight at 200x200, and returns the owner (still at frame 0, `run_frame`
/// not yet called) plus `fx`'s id.
fn mount(
    armed: Arc<AtomicBool>,
    calls: Arc<AtomicUsize>,
    alpha: u8,
    skip_paint: bool,
) -> (PipelineOwner, RenderId) {
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let (root_id, registry) = tree::mount(
        &mut owner,
        box_node(RenderFlex::row()).child(
            box_node(RenderRepaintBoundary::new()).child(
                box_node(PoisonedDescriptor {
                    armed,
                    calls,
                    alpha,
                    skip_paint,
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

/// The paint-phase twin of the test above: a panic while building the SAME
/// kind of descriptor, reached via an ordinary repaint rather than a
/// layer-only patch, poisons the frame with phase [`PoisonPhase::Paint`] --
/// once -- and a disarmed retry paints cleanly.
pub(crate) fn a_panicking_descriptor_under_a_repaint_poisons_the_frame_in_the_paint_phase() {
    let armed = Arc::new(AtomicBool::new(false));
    let calls = Arc::new(AtomicUsize::new(0));
    let (mut owner, fx) = mount(Arc::clone(&armed), Arc::clone(&calls), 128, false);

    let mut scene = SceneHost::new();
    let result = scene.run_frame(&mut owner);
    result.expect("first frame paints cleanly");
    let calls_before_arm = calls.load(Ordering::Relaxed);

    edit_render_object::<PoisonedDescriptor, _>(&mut owner, fx, |object| {
        object.armed.store(true, Ordering::Relaxed);
    });
    owner.mark_needs_paint(fx);

    let result = scene.run_frame(&mut owner);
    let observed = format!("{result:?}");
    let Err(flui_rendering::error::RenderError::Poisoned { phase, .. }) =
        result.map_err(flui_foundation::TreeError::into_error)
    else {
        panic!(
            "precondition: the armed descriptor must poison this pass \
             (paint); got {observed}"
        );
    };
    assert_eq!(
        phase,
        PoisonPhase::Paint,
        "a panic while recording an ordinary repaint's own effect layers \
         must surface as the paint phase, not the layer-update phase",
    );
    assert_eq!(
        calls.load(Ordering::Relaxed) - calls_before_arm,
        1,
        "the panicking descriptor must run exactly once for this poisoned \
         pass",
    );

    edit_render_object::<PoisonedDescriptor, _>(&mut owner, fx, |object| {
        object.armed.store(false, Ordering::Relaxed);
    });
    let result = scene.run_frame(&mut owner);
    let tree = result
        .expect("the retry paints cleanly")
        .expect("the retry produces a layer tree");
    drop(owner);

    assert_eq!(
        opacity_alphas(&tree)
            .iter()
            .map(|a| (a * 100.0).round())
            .collect::<Vec<f64>>(),
        [50.0],
        "the disarmed retry must produce a correct, ordinary repaint",
    );
}

/// A frame the descriptor poisons painted nothing, so the run reads it empty: no opacity, no
/// picture, not painted, instead of the layers of the frame before it.
pub(crate) fn a_failed_frame_reads_as_a_frame_that_painted_nothing() {
    let armed = Arc::new(AtomicBool::new(false));
    let mut run = RenderTester::mount(
        box_node(RenderFlex::row()).child(
            box_node(RenderRepaintBoundary::new()).child(
                box_node(PoisonedDescriptor {
                    armed: Arc::clone(&armed),
                    calls: Arc::new(AtomicUsize::new(0)),
                    alpha: 128,
                    skip_paint: false,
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

    run.update_paint::<PoisonedDescriptor>(fx, |object| {
        object.armed.store(true, Ordering::Relaxed);
    });
    run.try_pump()
        .expect_err("precondition: the armed descriptor poisons the frame");

    assert_eq!(run.paint().opacities(), Vec::<f64>::new());
    assert_eq!(run.paint().pictures(), 0);
    assert!(!run.painted(), "the failed frame produced no layer tree");
}
