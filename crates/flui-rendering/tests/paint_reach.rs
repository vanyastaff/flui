//! A subtree a clip hides is left out of the scene, and out of the next paint while it is
//! clean.
//!
//! The fixture is a 100 x 50 window that clips its children, 20 px strips stacked from its
//! top and shifted up by a scroll value at paint. Each strip counts its paints, and the
//! pictures of the scene say which strips it holds. A scene with strips left out has to be
//! the scene a first paint of the same tree produces, so every case that changes the tree
//! compares against a tree mounted in that state.

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use flui_foundation::geometry::{Matrix4, Offset, Point, Rect, Size};
use flui_foundation::{Leaf, RenderId, Variable};
use flui_layer::{Layer, LayerTree};
use flui_objects::{RenderOpacity, RenderRepaintBoundary};
use flui_painting::paint::{Clip, Paint};
use flui_painting::styling::Color;
use flui_rendering::{
    RenderUpdateImpact,
    constraints::BoxConstraints,
    context::{BoxHitTestContext, BoxLayoutContext, PaintContext},
    parent_data::BoxParentData,
    pipeline::PipelineOwner,
    testing::{
        RenderLabelRegistry, SceneHost, TreeNode, box_node, inspect, tree, update_render_object,
    },
    traits::RenderBox,
};

const STRIPS: usize = 5;
const STRIP_LABELS: [&str; STRIPS] = ["strip0", "strip1", "strip2", "strip3", "strip4"];
const STRIP_HEIGHT: f64 = 20.0;

/// Clips its children to its 100 x 50 box and paints child `i` at `i * 20 - scroll`.
#[derive(Debug)]
struct Window {
    scroll: f64,
    clip: Clip,
    /// Whether the children are painted under a transform, inside the clip.
    turned: bool,
}

impl Window {
    fn new() -> Self {
        Self {
            scroll: 0.0,
            clip: Clip::HardEdge,
            turned: false,
        }
    }
}

impl flui_foundation::inspect::Inspect for Window {
    fn kind(&self) -> &'static str {
        "Window"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for Window {
    type Arity = Variable;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        let loose = BoxConstraints::new(0.0, 100.0, 0.0, f64::INFINITY);
        for i in 0..ctx.child_count() {
            let _ = ctx.layout_child(i, loose)?;
            ctx.position_child(i, Offset::ZERO);
        }
        Ok(ctx.constrain(Size::new(100.0, 50.0)))
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Variable>) {
        let rect = Rect::from_origin_size(Point::ZERO, ctx.size());
        let scroll = self.scroll;
        let children = move |ctx: &mut PaintContext<'_, Variable>| {
            for i in 0..ctx.child_count() {
                #[expect(clippy::cast_precision_loss, reason = "a fixture of five children")]
                let top = i as f64 * STRIP_HEIGHT - scroll;
                ctx.paint_child_at(i, Offset::new(0.0, top));
            }
        };
        let turned = self.turned;
        ctx.with_clip_rect(rect, self.clip, |ctx| {
            if turned {
                ctx.with_transform(Matrix4::translation(0.0, 0.0, 0.0), children);
            } else {
                children(ctx);
            }
        });
    }

    fn hit_test(&self, _ctx: &mut BoxHitTestContext<'_, Variable, BoxParentData>) -> bool {
        false
    }
}

/// A 100 x 20 strip that counts its paints and draws `rise` px above its box.
#[derive(Debug)]
struct Strip {
    paints: Arc<AtomicUsize>,
    rise: f64,
}

impl flui_foundation::inspect::Inspect for Strip {
    fn kind(&self) -> &'static str {
        "Strip"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for Strip {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok(ctx.constrain(Size::new(100.0, STRIP_HEIGHT)))
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Leaf>) {
        self.paints.fetch_add(1, Ordering::Relaxed);
        ctx.canvas().draw_rect(
            Rect::from_ltrb(0.0, -self.rise, 100.0, STRIP_HEIGHT),
            &Paint::fill(Color::rgb(255, 0, 0)),
        );
    }

    fn hit_test(&self, _ctx: &mut BoxHitTestContext<'_, Leaf, BoxParentData>) -> bool {
        false
    }
}

/// A mounted window of [`STRIPS`] strips and the scene it paints into.
struct Stage {
    owner: PipelineOwner,
    scene: SceneHost,
    window: RenderId,
    strips: Vec<RenderId>,
    paints: Vec<Arc<AtomicUsize>>,
    labels: RenderLabelRegistry,
}

impl Stage {
    /// Mounts `window` over the strips, strip `i` given by `strip(i, node)`.
    fn mount(window: Window, strip: impl Fn(usize, TreeNode) -> TreeNode) -> Self {
        let paints: Vec<Arc<AtomicUsize>> =
            (0..STRIPS).map(|_| Arc::new(AtomicUsize::new(0))).collect();
        let mut root = box_node(window).label("window");
        for (i, count) in paints.iter().enumerate() {
            let leaf = box_node(Strip {
                paints: Arc::clone(count),
                rise: 0.0,
            })
            .label(STRIP_LABELS[i]);
            root = root.child(strip(i, leaf));
        }
        let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
        let (root_id, registry) = tree::mount(&mut owner, root);
        owner.set_root_id(Some(root_id));
        owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(100.0, 50.0))));
        let strips = STRIP_LABELS
            .iter()
            .map(|label| registry.get(label).expect("every strip is labelled"))
            .collect();
        Self {
            owner,
            scene: SceneHost::new(),
            window: registry.get("window").expect("the window is labelled"),
            strips,
            paints,
            labels: registry,
        }
    }

    fn plain(window: Window) -> Self {
        Self::mount(window, |_, strip| strip)
    }

    /// Runs a frame and returns the bounds of the scene's pictures, in paint order.
    fn frame(&mut self) -> Vec<Rect<f64>> {
        let tree = self
            .scene
            .run_frame(&mut self.owner)
            .expect("the frame succeeds")
            .expect("the frame paints");
        pictures(&tree)
    }

    fn paints(&self) -> Vec<usize> {
        self.paints
            .iter()
            .map(|count| count.load(Ordering::Relaxed))
            .collect()
    }

    fn update_window(&mut self, update: impl FnOnce(&mut Window)) {
        update_render_object::<Window>(&mut self.owner, self.window, |window| {
            update(window);
            RenderUpdateImpact::PAINT
        });
    }

    fn set_rise(&mut self, strip: usize, rise: f64) {
        update_render_object::<Strip>(&mut self.owner, self.strips[strip], |strip| {
            strip.rise = rise;
            RenderUpdateImpact::PAINT
        });
    }
}

/// The bounds of every picture under `tree`'s root, in paint order.
fn pictures(tree: &LayerTree) -> Vec<Rect<f64>> {
    fn walk(tree: &LayerTree, id: flui_foundation::LayerId, out: &mut Vec<Rect<f64>>) {
        let node = tree
            .get(id)
            .expect("every id in this walk came from the tree");
        if let Layer::Picture(picture) = node.layer() {
            out.push(
                picture
                    .picture()
                    .bounds()
                    .expect("every picture of the fixture draws a rect"),
            );
        }
        for &child in node.children() {
            walk(tree, child, out);
        }
    }
    let mut out = Vec::new();
    walk(tree, tree.root(), &mut out);
    out
}

/// The bounds of strip `i` painted under `scroll`.
fn strip_at(i: u32, scroll: f64) -> Rect<f64> {
    let top = f64::from(i) * STRIP_HEIGHT - scroll;
    Rect::from_ltrb(0.0, top, 100.0, top + STRIP_HEIGHT)
}

/// A first paint leaves the strips below the window out of the scene, and a repaint of the
/// window does not paint them again.
pub(crate) fn a_child_a_clip_hides_is_left_out_of_the_scene_and_of_the_next_paint() {
    let mut stage = Stage::plain(Window::new());
    let shown = vec![strip_at(0, 0.0), strip_at(1, 0.0), strip_at(2, 0.0)];
    assert_eq!(
        stage.frame(),
        shown,
        "strips 3 and 4 start below the clip, so the first scene holds three pictures",
    );
    assert_eq!(
        stage.paints(),
        vec![1; STRIPS],
        "a first paint learns each reach"
    );

    stage.owner.mark_needs_paint(stage.window);
    assert_eq!(stage.frame(), shown);
    assert_eq!(
        stage.paints(),
        vec![2, 2, 2, 1, 1],
        "the hidden strips are clean, so the repaint of the window skips them",
    );
}

/// A scroll paints the strips that come into the clip and leaves out the ones that left it,
/// which gives the scene a first paint under that scroll gives.
pub(crate) fn a_scroll_brings_in_what_was_left_out_and_leaves_out_what_it_hides() {
    let mut stage = Stage::plain(Window::new());
    let _ = stage.frame();
    stage.update_window(|window| window.scroll = 45.0);
    let scrolled = stage.frame();
    assert_eq!(
        scrolled,
        vec![strip_at(2, 45.0), strip_at(3, 45.0), strip_at(4, 45.0)],
    );
    assert_eq!(
        stage.paints(),
        vec![1, 1, 2, 2, 2],
        "strips 0 and 1 are clean and above the clip, so the scroll skips them",
    );

    let mut first = Stage::plain(Window {
        scroll: 45.0,
        ..Window::new()
    });
    assert_eq!(scrolled, first.frame());

    stage.update_window(|window| window.scroll = 0.0);
    assert_eq!(
        stage.frame(),
        vec![strip_at(0, 0.0), strip_at(1, 0.0), strip_at(2, 0.0)],
        "scrolled back, the strips left out under the scroll are painted again",
    );
}

/// A hidden strip that owes a paint is painted, since its reach may have changed: one that
/// now reaches into the clip joins the scene, and one that still does not is taken out again.
pub(crate) fn a_hidden_child_that_changes_is_painted_and_shown_only_if_it_reaches_the_clip() {
    let mut stage = Stage::plain(Window::new());
    let _ = stage.frame();

    stage.set_rise(3, 30.0);
    let grown = stage.frame();
    assert_eq!(
        grown,
        vec![
            strip_at(0, 0.0),
            strip_at(1, 0.0),
            strip_at(2, 0.0),
            Rect::from_ltrb(0.0, 30.0, 100.0, 80.0),
        ],
        "strip 3 now draws from y = 30, inside the clip",
    );
    assert_eq!(stage.paints()[3], 2);

    stage.set_rise(3, 5.0);
    assert_eq!(
        stage.frame(),
        vec![strip_at(0, 0.0), strip_at(1, 0.0), strip_at(2, 0.0)],
        "drawing from y = 55, strip 3 is below the clip again and leaves the scene",
    );
    assert_eq!(
        stage.paints()[3],
        3,
        "it was painted to learn that, then left out"
    );

    stage.owner.mark_needs_paint(stage.window);
    let _ = stage.frame();
    assert_eq!(
        stage.paints()[3],
        3,
        "and its new reach is the one the next paint reads",
    );
}

/// A repaint boundary holds a layer the scene keeps whatever its pixels do, so a hidden one
/// is still composed.
pub(crate) fn a_hidden_repaint_boundary_keeps_its_layer() {
    let mut stage = Stage::mount(Window::new(), |i, strip| {
        if i == 4 {
            box_node(RenderRepaintBoundary::new()).child(strip)
        } else {
            strip
        }
    });
    let tree = stage
        .scene
        .run_frame(&mut stage.owner)
        .expect("the frame succeeds")
        .expect("the frame paints");
    let offsets = inspect::layer_structure_with_depth(&tree)
        .iter()
        .filter(|(_, kind)| *kind == "Offset")
        .count();
    assert_eq!(
        offsets,
        2,
        "the root's layer and the hidden boundary's: {:?}",
        inspect::layer_structure_with_depth(&tree),
    );
    assert_eq!(
        pictures(&tree),
        vec![
            strip_at(0, 0.0),
            strip_at(1, 0.0),
            strip_at(2, 0.0),
            strip_at(0, 0.0),
        ],
        "strip 3 is left out; the boundary's strip is painted in the boundary's own space",
    );
}

/// Only a clip that bounds the content's own space hides: under `Clip::None` and under a
/// transform inside the clip every strip stays in the scene.
pub(crate) fn a_clip_that_does_not_bound_the_children_hides_none_of_them() {
    for window in [
        Window {
            clip: Clip::None,
            ..Window::new()
        },
        Window {
            turned: true,
            ..Window::new()
        },
    ] {
        let label = format!("{window:?}");
        let mut stage = Stage::plain(window);
        let all: Vec<_> = (0..5).map(|i| strip_at(i, 0.0)).collect();
        assert_eq!(stage.frame(), all, "{label}");
        stage.owner.mark_needs_paint(stage.window);
        assert_eq!(stage.frame(), all, "{label}");
        assert_eq!(stage.paints(), vec![2; STRIPS], "{label}");
    }
}

/// A layer update below a hidden child finds no layer in the content to patch. The frame
/// still succeeds with the child left out, and the child shows the updated layer once a
/// scroll brings it into the clip.
pub(crate) fn a_layer_update_under_a_hidden_child_shows_once_the_child_is_in_view() {
    let mut stage = Stage::mount(Window::new(), |i, strip| {
        if i == 4 {
            box_node(RenderOpacity::new(0.5))
                .label("opacity")
                .child(strip)
        } else {
            strip
        }
    });
    let shown = vec![strip_at(0, 0.0), strip_at(1, 0.0), strip_at(2, 0.0)];
    assert_eq!(stage.frame(), shown);

    let opacity = stage
        .labels
        .get("opacity")
        .expect("the opacity is labelled");
    update_render_object::<RenderOpacity>(&mut stage.owner, opacity, |o| o.set_opacity(0.25));
    assert_eq!(
        stage.frame(),
        shown,
        "the update of a layer that is left out changes nothing shown",
    );

    stage.update_window(|window| window.scroll = 45.0);
    let tree = stage
        .scene
        .run_frame(&mut stage.owner)
        .expect("the frame succeeds")
        .expect("the frame paints");
    assert_eq!(
        inspect::opacity_alphas(&tree)
            .iter()
            .map(|alpha| (alpha * 100.0).round())
            .collect::<Vec<f64>>(),
        [25.0],
        "in view, strip 4 is painted under the opacity it was last given",
    );
    assert_eq!(
        pictures(&tree),
        vec![strip_at(2, 45.0), strip_at(3, 45.0), strip_at(4, 45.0)],
    );

    update_render_object::<RenderOpacity>(&mut stage.owner, opacity, |o| o.set_opacity(0.75));
    let tree = stage
        .scene
        .run_frame(&mut stage.owner)
        .expect("the frame succeeds")
        .expect("the frame paints");
    assert_eq!(
        inspect::opacity_alphas(&tree)
            .iter()
            .map(|alpha| (alpha * 100.0).round())
            .collect::<Vec<f64>>(),
        [75.0],
        "and a later update of the layer is served",
    );
}
