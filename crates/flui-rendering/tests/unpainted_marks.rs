//! A mark for paint inside a subtree that no paint draws is let go of. Where a render object keeps the
//! subtree out of the picture on purpose, that is not a warning; where the pipeline lost it, it is.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use flui_foundation::geometry::AxisDirection;
use flui_foundation::geometry::Size;
use flui_foundation::inspect::{Fields, Inspect};
use flui_foundation::{RenderId, Variable};
use flui_objects::{
    RenderColoredBox, RenderIndexedStack, RenderOpacity, RenderRepaintBoundary,
    RenderSliverToBoxAdapter, RenderTheater, RenderViewport,
};
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::context::{BoxLayoutContext, PaintContext};
use flui_rendering::layout::Mounted;
use flui_rendering::parent_data::BoxParentData;
use flui_rendering::pipeline::PipelineOwner;
use flui_rendering::testing::{
    DrawList, SceneHost, TreeNode, box_node, sliver_node, tree, update_render_object,
};
use flui_rendering::traits::RenderBox;
use flui_rendering::view::ScrollPosition;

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

fn square() -> TreeNode {
    box_node(RenderColoredBox::red(10.0, 10.0))
}

/// A repaint boundary around a square, which a test marks for paint.
fn marked() -> TreeNode {
    box_node(Mounted::new(RenderRepaintBoundary))
        .child(square())
        .label("inside")
}

/// `hides`, which holds [`marked`], beside a square.
struct Hidden {
    owner: PipelineOwner,
    scene: SceneHost,
    hides: RenderId,
    inside: RenderId,
}

impl Hidden {
    fn new(hides: TreeNode) -> Self {
        let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
        let root = box_node(Mounted::new(flui_objects::RenderStack::new()))
            .child(square())
            .child(hides.label("hides"));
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
    let mut hidden = Hidden::new(box_node(Mounted::new(RenderOpacity::new(1.0))).child(marked()));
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
    let mut hidden = Hidden::new(box_node(RenderTheater::new()).child(marked()));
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

/// So is one in a child that is laid out and not painted: a page of a stack that shows another.
#[test]
fn a_mark_in_a_page_not_shown_is_not_warned_of() {
    let mut hidden = Hidden::new(
        box_node(Mounted::new(RenderIndexedStack::new()))
            .child(marked())
            .child(square()),
    );
    assert_eq!(hidden.frame(), (2, 0));
    let hides = hidden.hides;
    update_render_object::<Mounted<RenderIndexedStack>>(&mut hidden.owner, hides, |stack| {
        stack.update(&mut RenderIndexedStack::new().with_index(Some(1)))
    });
    hidden.owner.mark_needs_paint(hidden.inside);
    assert_eq!(hidden.frame(), (2, 0), "in the frame that shows the other");
}

/// A box that names its child as it paints, and lays it out while its switch is on.
#[derive(Debug)]
struct Keeps(Rc<Cell<bool>>);

impl Inspect for Keeps {
    fn kind(&self) -> &'static str {
        "Keeps"
    }

    fn inspect(&self, _: &mut Fields<'_>) {}
}

impl RenderBox for Keeps {
    type Arity = Variable;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        let constraints = *ctx.constraints();
        if self.0.get() {
            ctx.layout_child(0, constraints.loosen())?;
        }
        Ok(constraints.constrain(Size::new(20.0, 20.0)))
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Variable>) {
        ctx.paint_child(0);
    }
}

/// So is one in a child its parent holds and no longer lays out, as a lazy list does out of its
/// band.
#[test]
fn a_mark_in_a_child_no_longer_laid_out_is_not_warned_of() {
    let keeps = Rc::new(Cell::new(true));
    let mut hidden = Hidden::new(box_node(Keeps(keeps.clone())).child(marked()));
    assert_eq!(hidden.frame(), (2, 0));
    keeps.set(false);
    hidden.owner.mark_needs_layout(hidden.hides);
    hidden.owner.mark_needs_paint(hidden.inside);
    assert_eq!(hidden.frame(), (1, 0));
}

/// So is one in a sliver scrolled out of view, whose viewport names it as it paints and leaves it
/// out by its geometry.
#[test]
fn a_mark_in_a_sliver_scrolled_out_of_view_is_not_warned_of() {
    let viewport = box_node(RenderViewport::new(AxisDirection::TopToBottom))
        .child(sliver_node(RenderSliverToBoxAdapter::new()).child(marked()))
        .child(
            sliver_node(RenderSliverToBoxAdapter::new())
                .child(box_node(RenderColoredBox::red(10.0, 400.0))),
        );
    let mut hidden = Hidden::new(viewport);
    assert_eq!(hidden.frame(), (3, 0));
    let scroll = |hidden: &mut Hidden, to| {
        let hides = hidden.hides;
        update_render_object::<RenderViewport>(&mut hidden.owner, hides, |viewport| {
            viewport.set_offset(ScrollPosition::fixed(to))
        });
    };
    scroll(&mut hidden, 60.0);
    hidden.owner.mark_needs_paint(hidden.inside);
    assert_eq!(hidden.frame(), (2, 0), "in the frame that scrolls it out");
    hidden.owner.mark_needs_paint(hidden.inside);
    assert_eq!(hidden.frame(), (2, 0), "and while it is out of view");
    scroll(&mut hidden, 0.0);
    assert_eq!(hidden.frame(), (3, 0), "it is back");
}

/// A mark no paint can come to, in a tree beside the one of the root, is a warning.
#[test]
fn a_mark_no_paint_reaches_is_warned_of() {
    let mut shown =
        Hidden::new(box_node(Mounted::new(flui_objects::RenderStack::new())).child(marked()));
    assert_eq!(shown.frame(), (2, 0));
    let (stray, _) = tree::mount(
        &mut shown.owner,
        box_node(Mounted::new(RenderRepaintBoundary)).child(square()),
    );
    shown.owner.mark_needs_paint(stray);
    shown.owner.mark_needs_paint(shown.inside);
    assert_eq!(shown.frame(), (2, 1));
}
