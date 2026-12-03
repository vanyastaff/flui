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

use flui_foundation::geometry::{Matrix4, Offset, Point, RRect, Rect, Size};
use flui_foundation::{Leaf, RenderId, Variable};
use flui_layer::{Layer, LayerTree};
use flui_objects::{RenderOpacity, RenderRepaintBoundary, RenderTransform};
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

/// What [`pictures`] answers for a picture that fills its canvas.
const FLOOD: Rect<f64> = Rect::from_ltrb(0.0, 0.0, f64::INFINITY, f64::INFINITY);

/// Where a [`Window`] paints its children relative to its clip.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Shape {
    /// Every child inside the clip.
    Plain,
    /// The clip is a rounded rect.
    Rounded,
    /// Every child under a transform, inside the clip.
    Turned,
    /// The first child under a transform inside the clip, the others beside the transform.
    TurnedFirst,
    /// The last child after the clip has closed.
    LastOutside,
    /// The last child twice: 200 px below the window, then at the window's top.
    LastTwice,
}

/// Clips its children to its 100 x 50 box and paints child `i` at `i * pitch - scroll`.
#[derive(Debug)]
struct Window {
    scroll: f64,
    clip: Clip,
    shape: Shape,
    pitch: f64,
}

impl Window {
    fn new() -> Self {
        Self {
            scroll: 0.0,
            clip: Clip::HardEdge,
            shape: Shape::Plain,
            pitch: STRIP_HEIGHT,
        }
    }

    fn shaped(shape: Shape) -> Self {
        Self {
            shape,
            ..Self::new()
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
        let (scroll, pitch, shape) = (self.scroll, self.pitch, self.shape);
        let count = ctx.child_count();
        #[expect(clippy::cast_precision_loss, reason = "a fixture of a few children")]
        let top = move |i: usize| i as f64 * pitch - scroll;
        let inside = match shape {
            Shape::LastOutside | Shape::LastTwice => count.saturating_sub(1),
            _ => count,
        };
        let children = move |ctx: &mut PaintContext<'_, Variable>| match shape {
            Shape::Turned => {
                ctx.with_transform(Matrix4::translation(0.0, 0.0, 0.0), |ctx| {
                    for i in 0..inside {
                        ctx.paint_child_at(i, Offset::new(0.0, top(i)));
                    }
                });
            }
            Shape::TurnedFirst => {
                ctx.with_transform(Matrix4::translation(0.0, 0.0, 0.0), |ctx| {
                    ctx.paint_child_at(0, Offset::new(0.0, top(0)));
                });
                for i in 1..inside {
                    ctx.paint_child_at(i, Offset::new(0.0, top(i)));
                }
            }
            _ => {
                for i in 0..inside {
                    ctx.paint_child_at(i, Offset::new(0.0, top(i)));
                }
                if shape == Shape::LastTwice && count > 0 {
                    ctx.paint_child_at(count - 1, Offset::new(0.0, 200.0));
                    ctx.paint_child_at(count - 1, Offset::ZERO);
                }
            }
        };
        if shape == Shape::Rounded {
            ctx.with_clip_rrect(RRect::from_rect_circular(rect, 4.0), self.clip, children);
        } else {
            ctx.with_clip_rect(rect, self.clip, children);
        }
        if shape == Shape::LastOutside && count > 0 {
            ctx.paint_child_at(count - 1, Offset::new(0.0, top(count - 1)));
        }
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
    /// Whether the paint reads its paint anchor.
    anchored: bool,
    /// Whether the paint fills the whole canvas instead of its rect.
    flood: bool,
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
        if self.anchored {
            let _ = ctx.paint_anchor();
        }
        let paint = Paint::fill(Color::rgb(255, 0, 0));
        if self.flood {
            ctx.canvas().draw_paint(&paint);
        } else {
            ctx.canvas().draw_rect(
                Rect::from_ltrb(0.0, -self.rise, 100.0, STRIP_HEIGHT),
                &paint,
            );
        }
    }

    fn hit_test(&self, _ctx: &mut BoxHitTestContext<'_, Leaf, BoxParentData>) -> bool {
        false
    }
}

/// The strips of one stage, each with the count of its paints.
#[derive(Default)]
struct Strips {
    paints: Vec<Arc<AtomicUsize>>,
}

impl Strips {
    /// The next strip, labelled by its number.
    fn next(&mut self) -> TreeNode {
        let count = Arc::new(AtomicUsize::new(0));
        let label = STRIP_LABELS[self.paints.len()];
        self.paints.push(Arc::clone(&count));
        box_node(Strip {
            paints: count,
            rise: 0.0,
            anchored: false,
            flood: false,
        })
        .label(label)
    }
}

/// A mounted window over strips and the scene it paints into.
struct Stage {
    owner: PipelineOwner,
    scene: SceneHost,
    window: RenderId,
    strips: Vec<RenderId>,
    paints: Vec<Arc<AtomicUsize>>,
    labels: RenderLabelRegistry,
}

impl Stage {
    /// Mounts `window` over [`STRIPS`] strips, strip `i` given by `strip(i, node)`.
    fn mount(window: Window, strip: impl Fn(usize, TreeNode) -> TreeNode) -> Self {
        let mut strips = Strips::default();
        let mut root = box_node(window).label("window");
        for i in 0..STRIPS {
            root = root.child(strip(i, strips.next()));
        }
        Self::of(root, strips)
    }

    /// Mounts `root`, whose window is labelled `window`, over the strips `strips` handed out.
    fn of(root: TreeNode, strips: Strips) -> Self {
        let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
        let (root_id, registry) = tree::mount(&mut owner, root);
        owner.set_root_id(Some(root_id));
        owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(100.0, 50.0))));
        let ids = STRIP_LABELS[..strips.paints.len()]
            .iter()
            .map(|label| registry.get(label).expect("every strip is labelled"))
            .collect();
        Self {
            owner,
            scene: SceneHost::new(),
            window: registry.get("window").expect("the window is labelled"),
            strips: ids,
            paints: strips.paints,
            labels: registry,
        }
    }

    fn plain(window: Window) -> Self {
        Self::mount(window, |_, strip| strip)
    }

    /// Runs a frame and returns its layer tree.
    fn tree(&mut self) -> LayerTree {
        self.scene
            .run_frame(&mut self.owner)
            .expect("the frame succeeds")
            .expect("the frame paints")
    }

    /// Runs a frame and returns the bounds of the scene's pictures, in paint order.
    fn frame(&mut self) -> Vec<Rect<f64>> {
        pictures(&self.tree())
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
            // A picture without bounds fills its canvas: `FLOOD` stands for it.
            out.push(picture.picture().bounds().unwrap_or(FLOOD));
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
            shape: Shape::Turned,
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

/// How many layers of `kind` the tree holds.
fn layers_of(tree: &LayerTree, kind: &str) -> usize {
    inspect::layer_structure_with_depth(tree)
        .iter()
        .filter(|(_, layer)| *layer == kind)
        .count()
}

/// A rounded clip hides as a rect clip does, and with `Clip::None` it hides nothing.
pub(crate) fn a_rounded_clip_hides_what_is_outside_it_unless_it_clips_nothing() {
    let mut stage = Stage::plain(Window::shaped(Shape::Rounded));
    assert_eq!(
        stage.frame(),
        vec![strip_at(0, 0.0), strip_at(1, 0.0), strip_at(2, 0.0)],
    );

    let mut open = Stage::plain(Window {
        clip: Clip::None,
        ..Window::shaped(Shape::Rounded)
    });
    assert_eq!(open.frame().len(), STRIPS);
}

/// A clip hides only what is painted while it is open: a child painted after it closed
/// shows wherever it is, and a child painted beside a transform inside the clip is hidden
/// by the clip as before.
pub(crate) fn a_clip_hides_only_what_is_painted_inside_it() {
    let mut after = Stage::plain(Window::shaped(Shape::LastOutside));
    assert_eq!(
        after.frame(),
        vec![
            strip_at(0, 0.0),
            strip_at(1, 0.0),
            strip_at(2, 0.0),
            strip_at(4, 0.0),
        ],
        "strip 3 is below the clip; strip 4 is painted after the clip closed",
    );

    let mut beside = Stage::plain(Window::shaped(Shape::TurnedFirst));
    assert_eq!(
        beside.frame(),
        vec![strip_at(0, 0.0), strip_at(1, 0.0), strip_at(2, 0.0)],
        "the transform around strip 0 closed before the others were painted",
    );
}

/// An outer window over an inner one and one strip, 60 px apart; the inner one holds the
/// first five strips.
fn nested(outer: Window, inner: Window) -> Stage {
    let mut strips = Strips::default();
    let mut inner = box_node(inner).label("inner");
    for _ in 0..STRIPS {
        inner = inner.child(strips.next());
    }
    let root = box_node(Window {
        pitch: 60.0,
        ..outer
    })
    .label("window")
    .child(inner)
    .child(box_node(Strip {
        paints: Arc::new(AtomicUsize::new(0)),
        rise: 0.0,
        anchored: false,
        flood: false,
    }));
    Stage::of(root, strips)
}

/// A window's reach is what shows through its own clip: it is in the scene while its clip
/// is in view, whatever its children draw, and out of it once its clip is, however far its
/// children would reach without the clip.
pub(crate) fn a_clipped_subtree_reaches_as_far_as_its_clip() {
    let mut stage = nested(Window::new(), Window::new());
    let tree = stage.tree();
    assert_eq!(
        pictures(&tree),
        vec![strip_at(0, 0.0), strip_at(1, 0.0), strip_at(2, 0.0)],
        "the inner window is in view, so its visible strips are in the scene",
    );
    let clips = layers_of(&tree, "ClipRect");
    assert_eq!(clips, 2, "{:?}", inspect::layer_structure_with_depth(&tree));

    // The inner window's box is now at -60..-10. Unclipped, its strips 3 and 4 would draw at
    // 0..40; its clip hides them, so the whole window is left out with its clip layer.
    stage.update_window(|window| window.scroll = 60.0);
    let tree = stage.tree();
    assert_eq!(pictures(&tree), vec![strip_at(0, 0.0)]);
    assert_eq!(
        layers_of(&tree, "ClipRect"),
        1,
        "{:?}",
        inspect::layer_structure_with_depth(&tree),
    );
}

/// A clip hides through a child that does not clip: the strips of an unclipped group are
/// left out by the window above it, and the group keeps the reach of the strips it skipped,
/// so a scroll that brings them in paints the group again.
pub(crate) fn a_clip_hides_through_a_group_that_keeps_the_reach_of_what_it_skipped() {
    let group = Window {
        clip: Clip::None,
        ..Window::new()
    };
    let mut stage = nested(Window::new(), group);
    assert_eq!(
        stage.frame(),
        vec![strip_at(0, 0.0), strip_at(1, 0.0), strip_at(2, 0.0)],
        "strips 3 and 4 of the group are below the outer clip",
    );

    let inner = stage.labels.get("inner").expect("the group is labelled");
    stage.owner.mark_needs_paint(inner);
    let _ = stage.frame();
    assert_eq!(
        stage.paints(),
        vec![2, 2, 2, 1, 1],
        "the group's repaint skips its hidden strips",
    );

    stage.update_window(|window| window.scroll = 70.0);
    assert_eq!(
        stage.frame(),
        vec![
            strip_at(3, 70.0),
            strip_at(4, 70.0),
            Rect::from_ltrb(0.0, -10.0, 100.0, 10.0),
        ],
        "the group is clean, and its reach still holds the strips it skipped",
    );
}

/// A node under a transform of its own draws where the transform puts it: it is painted
/// whatever the clip, and so is everything under it.
pub(crate) fn a_child_under_its_own_transform_is_not_hidden_by_where_it_was_laid_out() {
    let mut stage = Stage::mount(Window::new(), |i, strip| {
        if i == 4 {
            box_node(RenderTransform::scale(1.0, 0.25)).child(strip)
        } else {
            strip
        }
    });
    assert_eq!(
        stage.frame().len(),
        4,
        "strip 4 is laid out below the clip, and its transform may draw it anywhere",
    );

    // A group of four strips laid out from y = 80, under a transform.
    let mut strips = Strips::default();
    let first = strips.next();
    let mut group = box_node(Window {
        clip: Clip::None,
        ..Window::new()
    });
    for _ in 1..STRIPS {
        group = group.child(strips.next());
    }
    let root = box_node(Window {
        pitch: 80.0,
        ..Window::new()
    })
    .label("window")
    .child(first)
    .child(box_node(RenderTransform::scale(1.0, 0.25)).child(group));
    let mut stage = Stage::of(root, strips);
    assert_eq!(
        stage.frame().len(),
        STRIPS,
        "under the transform no clip above it hides a strip of the group",
    );
}

/// The decision is made where a parent has several children: an only child stays in the
/// scene though the clip hides it, and the second of two children is left out.
pub(crate) fn only_a_parent_of_several_children_leaves_one_out() {
    let mut strips = Strips::default();
    let root = box_node(Window {
        scroll: 100.0,
        ..Window::new()
    })
    .label("window")
    .child(strips.next());
    let mut only = Stage::of(root, strips);
    assert_eq!(only.frame(), vec![strip_at(0, 100.0)]);

    let mut strips = Strips::default();
    let root = box_node(Window {
        pitch: 60.0,
        ..Window::new()
    })
    .label("window")
    .child(strips.next())
    .child(strips.next());
    let mut two = Stage::of(root, strips);
    assert_eq!(two.frame(), vec![strip_at(0, 0.0)]);

    // Left as the only child, the second strip is no longer the window's to leave out,
    // though its reach among two children was kept and the clip hides it.
    let second = two.strips[1];
    assert!(two.owner.set_render_children(two.window, &[second]));
    two.update_window(|window| window.scroll = 100.0);
    assert_eq!(two.frame(), vec![strip_at(0, 100.0)]);
}

/// A reach kept while a parent had several children is not read after the child was painted
/// as its parent's only one: back among several, the child shows what it draws now.
pub(crate) fn a_reach_kept_among_siblings_is_forgotten_by_a_paint_as_an_only_child() {
    let mut strips = Strips::default();
    let root = box_node(Window {
        pitch: 60.0,
        ..Window::new()
    })
    .label("window")
    .child(strips.next())
    .child(strips.next());
    let mut stage = Stage::of(root, strips);
    assert_eq!(stage.frame(), vec![strip_at(0, 0.0)]);

    let (first, second) = (stage.strips[0], stage.strips[1]);
    assert!(stage.owner.set_render_children(stage.window, &[second]));
    stage.set_rise(1, 55.0);
    assert_eq!(
        stage.frame(),
        vec![Rect::from_ltrb(0.0, -55.0, 100.0, 20.0)],
        "alone, the second strip is painted at the window's top",
    );

    assert!(
        stage
            .owner
            .set_render_children(stage.window, &[first, second])
    );
    assert_eq!(
        stage.frame(),
        vec![strip_at(0, 0.0), Rect::from_ltrb(0.0, 5.0, 100.0, 80.0)],
        "at y = 60 the second strip now draws from y = 5, inside the clip",
    );
}

/// What the scene reads besides pixels pins the subtree that holds it: a repaint boundary
/// under a hidden child keeps its layer, a hidden strip that read its paint anchor stays,
/// and a strip that starts to fill its canvas is no longer skipped as the hidden rect it was.
pub(crate) fn a_hidden_child_the_scene_reads_besides_its_pixels_stays_in_it() {
    let mut stage = Stage::mount(Window::new(), |i, strip| {
        if i == 4 {
            box_node(RenderOpacity::new(0.5))
                .child(box_node(RenderRepaintBoundary::new()).child(strip))
        } else {
            strip
        }
    });
    let tree = stage.tree();
    assert_eq!(
        layers_of(&tree, "Offset"),
        2,
        "the root's layer and the hidden boundary's: {:?}",
        inspect::layer_structure_with_depth(&tree),
    );

    let mut stage = Stage::plain(Window::new());
    update_render_object::<Strip>(&mut stage.owner, stage.strips[4], |strip| {
        strip.anchored = true;
        RenderUpdateImpact::PAINT
    });
    assert_eq!(
        stage.frame(),
        vec![
            strip_at(0, 0.0),
            strip_at(1, 0.0),
            strip_at(2, 0.0),
            strip_at(4, 0.0),
        ],
        "strip 4 read its anchor, so where it draws is not its own to know",
    );

    let mut stage = Stage::plain(Window::new());
    let _ = stage.frame();
    update_render_object::<Strip>(&mut stage.owner, stage.strips[3], |strip| {
        strip.flood = true;
        RenderUpdateImpact::PAINT
    });
    let flooded = vec![strip_at(0, 0.0), strip_at(1, 0.0), strip_at(2, 0.0), FLOOD];
    assert_eq!(stage.frame(), flooded);
    stage.owner.mark_needs_paint(stage.window);
    assert_eq!(
        stage.frame(),
        flooded,
        "clean, strip 3 is not skipped by the reach it had as a rect",
    );
}

/// A child painted twice in one content, left out where it is hidden and shown where it is
/// not, keeps the layer of its own effect at the place it shows.
pub(crate) fn a_child_left_out_at_one_place_is_painted_with_its_effect_at_another() {
    let mut stage = Stage::mount(Window::shaped(Shape::LastTwice), |i, strip| {
        if i == 4 {
            box_node(RenderOpacity::new(0.5)).child(strip)
        } else {
            strip
        }
    });
    let tree = stage.tree();
    assert_eq!(
        pictures(&tree),
        vec![
            strip_at(0, 0.0),
            strip_at(1, 0.0),
            strip_at(2, 0.0),
            strip_at(0, 0.0),
        ],
        "strip 3 is below the clip; strip 4 shows at the top and not 200 px below",
    );
    assert_eq!(
        inspect::opacity_alphas(&tree)
            .iter()
            .map(|alpha| (alpha * 100.0).round())
            .collect::<Vec<f64>>(),
        [50.0],
    );
}
