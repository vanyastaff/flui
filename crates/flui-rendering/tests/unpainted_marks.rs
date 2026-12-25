//! A mark for paint inside a subtree that no paint draws is let go of. Where a render object keeps the
//! subtree out of the picture on purpose, that is not a warning; where the pipeline lost it, it is.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use flui_foundation::RenderId;
use flui_foundation::geometry::Size;
use flui_objects::{RenderColoredBox, RenderOpacity, RenderRepaintBoundary, RenderTheater};
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::layout::Mounted;
use flui_rendering::pipeline::PipelineOwner;
use flui_rendering::testing::{
    DrawList, SceneHost, TreeNode, box_node, tree, update_render_object,
};

/// Counts the warnings of the paint.
#[derive(Clone, Default)]
struct Warnings(Arc<AtomicUsize>);

impl tracing::Subscriber for Warnings {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        metadata.is_event()
            && *metadata.level() == tracing::Level::WARN
            && metadata.target() == "flui_rendering::pipeline::owner::paint"
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, _: &tracing::Event<'_>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

/// `hides` over a repaint boundary around a square, beside another square.
struct Hidden {
    owner: PipelineOwner,
    scene: SceneHost,
    hides: RenderId,
    inside: RenderId,
}

impl Hidden {
    fn new(hides: TreeNode) -> Self {
        let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
        let square = || box_node(RenderColoredBox::red(10.0, 10.0));
        let boundary = box_node(Mounted::new(RenderRepaintBoundary)).child(square());
        let root = box_node(flui_objects::RenderStack::new())
            .child(square())
            .child(hides.label("hides").child(boundary.label("inside")));
        let (root, labels) = tree::mount(&mut owner, root);
        owner.set_root_id(Some(root));
        owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(100.0, 50.0))));
        Self {
            owner,
            scene: SceneHost::new(),
            hides: labels.get("hides").expect("labelled"),
            inside: labels.get("inside").expect("labelled"),
        }
    }

    /// Runs a frame, and answers how many squares it shows and how often it warned.
    fn frame(&mut self) -> (usize, usize) {
        let warnings = Warnings::default();
        // A second dispatcher keeps the callsites' interest from being cached against another
        // thread's empty default.
        let _second = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
        tracing::subscriber::with_default(warnings.clone(), || {
            tracing::callsite::rebuild_interest_cache();
            let _ = self
                .scene
                .run_frame(&mut self.owner)
                .expect("the frame runs");
        });
        tracing::callsite::rebuild_interest_cache();
        let shown = DrawList::of_scene(Some(self.scene.version()), |_| true);
        (shown.rects().len(), warnings.0.load(Ordering::Relaxed))
    }
}

/// A boundary marked under an opacity of zero, which leaves its child out, is no warning, and shows
/// once the opacity rises, as it is by then.
#[test]
fn a_mark_under_a_box_that_hides_its_child_is_not_warned_of() {
    let mut hidden = Hidden::new(box_node(Mounted::new(RenderOpacity::new(1.0))));
    assert_eq!(hidden.frame(), (2, 0));
    let fade = |hidden: &mut Hidden, opacity| {
        let hides = hidden.hides;
        update_render_object::<Mounted<RenderOpacity>>(&mut hidden.owner, hides, |fade| {
            fade.update(&mut RenderOpacity::new(opacity))
        });
    };
    fade(&mut hidden, 0.0);
    hidden.owner.mark_needs_paint(hidden.inside);
    assert_eq!(hidden.frame(), (1, 0), "in the frame that hides it");
    hidden.owner.mark_needs_paint(hidden.inside);
    assert_eq!(hidden.frame(), (1, 0), "and while it is hidden");
    fade(&mut hidden, 1.0);
    assert_eq!(hidden.frame(), (2, 0), "it is back");
}

/// So is one in a child its parent does not paint: a page an opaque one covers.
#[test]
fn a_mark_under_a_covered_page_is_not_warned_of() {
    let mut hidden = Hidden::new(box_node(RenderTheater::new()));
    assert_eq!(hidden.frame(), (2, 0));
    let hides = hidden.hides;
    update_render_object::<RenderTheater>(&mut hidden.owner, hides, |theater| {
        theater.set_skip_count(1)
    });
    hidden.owner.mark_needs_paint(hidden.inside);
    assert_eq!(hidden.frame(), (1, 0), "in the frame that covers it");
    hidden.owner.mark_needs_paint(hidden.inside);
    assert_eq!(hidden.frame(), (1, 0), "and while it is covered");
    update_render_object::<RenderTheater>(&mut hidden.owner, hides, |theater| {
        theater.set_skip_count(0)
    });
    assert_eq!(hidden.frame(), (2, 0), "it is back");
}
