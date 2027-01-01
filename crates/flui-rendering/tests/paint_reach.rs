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
use flui_layer::LayerLink;
use flui_layer::{Entry, LayerTree, Placement, SceneNode, TrackTime};
use flui_objects::{
    RectClip, RenderAnnotatedRegion, RenderBackdropFilter, RenderClipRect, RenderFollowerLayer,
    RenderLeaderLayer, RenderOpacity, RenderRepaintBoundary, RenderShaderMask, RenderTransform,
};
use flui_painting::paint::{BlendMode, Clip, FilterLength, ImageFilter, Paint, Shader};
use flui_painting::styling::Color;
use flui_painting::{Canvas, DrawOp, LineMesh, LineWidth};
use flui_rendering::layout::Mounted;
use flui_rendering::{
    RenderUpdateImpact,
    constraints::BoxConstraints,
    context::{BoxHitTestContext, BoxLayoutContext, PaintContext},
    parent_data::BoxParentData,
    pipeline::PipelineOwner,
    testing::{
        DrawList, RenderLabelRegistry, SceneHost, TreeNode, box_node, frame::shown_commands,
        inspect, tree, update_render_object,
    },
    traits::{PaintEffects, PaintTransform, RenderBox},
};

pub(crate) const STRIPS: usize = 5;
pub(crate) const STRIP_LABELS: [&str; 8] = [
    "strip0", "strip1", "strip2", "strip3", "strip4", "strip5", "strip6", "strip7",
];
/// Labels for what a test wraps each strip in.
pub(crate) const ROW_LABELS: [&str; STRIPS] = ["row0", "row1", "row2", "row3", "row4"];
pub(crate) const STRIP_HEIGHT: f64 = 20.0;

/// What [`Stage::drawn`] answers for a fill of the whole canvas.
const FLOOD: Rect<f64> = Rect::from_ltrb(0.0, 0.0, f64::INFINITY, f64::INFINITY);

/// Where a [`Window`] paints its children relative to its clip.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Shape {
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
    /// The last child twice: 400 px below the window, then at the window's top.
    LastTwice,
    /// The last child twice: at the window's top, then 400 px below the window.
    LastTwiceHiddenLast,
}

/// Clips its children to its 100 x 50 box and paints child `i` at `i * pitch - scroll`.
#[derive(Debug)]
pub(crate) struct Window {
    pub(crate) scroll: f64,
    pub(crate) clip: Clip,
    pub(crate) shape: Shape,
    pub(crate) pitch: f64,
    /// The least height asked of the last child.
    pub(crate) stretch: f64,
    /// How far above the window's top a child painted twice is painted to show: the
    /// distance its ink lies below its box.
    pub(crate) lift: f64,
}

impl Window {
    pub(crate) fn new() -> Self {
        Self {
            scroll: 0.0,
            clip: Clip::HardEdge,
            shape: Shape::Plain,
            pitch: STRIP_HEIGHT,
            stretch: 0.0,
            lift: 0.0,
        }
    }

    pub(crate) fn shaped(shape: Shape) -> Self {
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
        let count = ctx.child_count();
        for i in 0..count {
            // The last child is asked to be at least `stretch` px tall.
            let least = if i + 1 == count { self.stretch } else { 0.0 };
            let loose = BoxConstraints::new(0.0, 100.0, least, f64::INFINITY);
            let _ = ctx.layout_child(i, loose)?;
            ctx.position_child(i, Offset::ZERO);
        }
        Ok(ctx.constrain(Size::new(100.0, 50.0)))
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Variable>) {
        let rect = Rect::from_origin_size(Point::ZERO, ctx.size());
        let (scroll, pitch, shape) = (self.scroll, self.pitch, self.shape);
        let shown = Offset::new(0.0, -self.lift);
        let count = ctx.child_count();
        #[expect(clippy::cast_precision_loss, reason = "a fixture of a few children")]
        let top = move |i: usize| i as f64 * pitch - scroll;
        let inside = match shape {
            Shape::LastOutside | Shape::LastTwice | Shape::LastTwiceHiddenLast => {
                count.saturating_sub(1)
            }
            _ => count,
        };
        let children = move |ctx: &mut PaintContext<'_, Variable>| match shape {
            Shape::Turned => {
                ctx.with_transform(
                    PaintTransform::at_rest(Matrix4::translation(0.0, 0.0, 0.0)),
                    |ctx| {
                        for i in 0..inside {
                            ctx.paint_child_at(i, Offset::new(0.0, top(i)));
                        }
                    },
                );
            }
            Shape::TurnedFirst => {
                ctx.with_transform(
                    PaintTransform::at_rest(Matrix4::translation(0.0, 0.0, 0.0)),
                    |ctx| {
                        ctx.paint_child_at(0, Offset::new(0.0, top(0)));
                    },
                );
                for i in 1..inside {
                    ctx.paint_child_at(i, Offset::new(0.0, top(i)));
                }
            }
            _ => {
                for i in 0..inside {
                    ctx.paint_child_at(i, Offset::new(0.0, top(i)));
                }
                if shape == Shape::LastTwiceHiddenLast && count > 0 {
                    ctx.paint_child_at(count - 1, shown);
                    ctx.paint_child_at(count - 1, Offset::new(0.0, 400.0));
                }
                if shape == Shape::LastTwice && count > 0 {
                    ctx.paint_child_at(count - 1, Offset::new(0.0, 400.0));
                    ctx.paint_child_at(count - 1, shown);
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

/// A 100 x 20 strip that counts its paints and draws `rise` px above its box, and as much
/// higher as its constraints made it taller than 20.
#[derive(Debug)]
pub(crate) struct Strip {
    pub(crate) paints: Arc<AtomicUsize>,
    pub(crate) rise: f64,
    /// Whether it draws where the content starts, not at its own origin: it sets the
    /// canvas transform to the identity first.
    pub(crate) unplaced: bool,
    /// How far below its box it draws.
    pub(crate) sunk: f64,
    /// Whether the paint reads its paint anchor.
    pub(crate) anchored: bool,
    /// Whether the paint fills the whole canvas instead of its rect.
    pub(crate) flood: bool,
    /// Whether it draws a line along its top instead of its rect, 40 pixels wide on any screen.
    pub(crate) ruled: bool,
    /// Whether it clips what it draws to its own box.
    pub(crate) clipped: bool,
    /// Whether the paint panics.
    pub(crate) fails: bool,
    /// Whether the strip rises by 30 px for each unit of the pixel ratio above 1.
    pub(crate) by_ratio: bool,
    /// The rise it states the bound of its drawing by, right or wrong.
    pub(crate) stated: Option<f64>,
    pub(crate) color: Color,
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
        assert!(!self.fails, "this strip cannot paint");
        if self.anchored {
            let _ = ctx.paint_anchor();
        }
        let paint = Paint::fill(self.color);
        if self.unplaced {
            ctx.canvas().set_transform(Matrix4::identity());
        }
        let rise = if self.by_ratio {
            (ctx.device_pixel_ratio().get() - 1.0) * 30.0
        } else {
            self.rise
        } + (ctx.size().height - STRIP_HEIGHT);
        let risen =
            |rise: f64| Rect::from_ltrb(0.0, self.sunk - rise, 100.0, self.sunk + STRIP_HEIGHT);
        let draw = |canvas: &mut Canvas, paint: &Paint| {
            if self.clipped {
                canvas.clip_rect(Rect::from_ltrb(0.0, 0.0, 100.0, STRIP_HEIGHT));
            }
            if self.flood {
                canvas.draw_paint(paint);
            } else if self.ruled {
                let line = LineMesh::builder()
                    .line([[0.0, 0.0], [100.0, 0.0]])
                    .finish();
                let line = line.expect("points within reach");
                canvas.draw_line_mesh(&line, LineWidth::Physical(40.0), paint.color);
            } else {
                canvas.draw_rect(risen(rise), paint);
            }
        };
        if let Some(stated) = self.stated {
            // A blend mode whose ink a debug build does not judge, so that a wrong bound stands.
            let paint = paint.with_blend_mode(BlendMode::Src);
            ctx.draw_within(risen(stated), |canvas| draw(canvas, &paint));
        } else {
            draw(ctx.canvas(), &paint);
        }
    }

    fn hit_test(&self, _ctx: &mut BoxHitTestContext<'_, Leaf, BoxParentData>) -> bool {
        false
    }
}

/// The strips of one stage, each with the count of its paints.
#[derive(Default)]
pub(crate) struct Strips {
    paints: Vec<Arc<AtomicUsize>>,
}

impl Strips {
    /// The next strip, labelled by its number.
    pub(crate) fn next(&mut self) -> TreeNode {
        let count = Arc::new(AtomicUsize::new(0));
        let label = STRIP_LABELS[self.paints.len()];
        self.paints.push(Arc::clone(&count));
        box_node(Strip {
            paints: count,
            rise: 0.0,
            sunk: 0.0,
            unplaced: false,
            anchored: false,
            flood: false,
            ruled: false,
            clipped: false,
            fails: false,
            by_ratio: false,
            stated: None,
            color: Color::rgb(255, 0, 0),
        })
        .label(label)
    }
}

/// A mounted window over strips and the scene it paints into.
pub(crate) struct Stage {
    pub(crate) owner: PipelineOwner,
    scene: SceneHost,
    pub(crate) window: RenderId,
    pub(crate) strips: Vec<RenderId>,
    pub(crate) paints: Vec<Arc<AtomicUsize>>,
    pub(crate) labels: RenderLabelRegistry,
    /// How often the owner asked its host for a frame.
    wakes: Arc<AtomicUsize>,
}

impl Stage {
    /// Mounts `window` over [`STRIPS`] strips, strip `i` given by `strip(i, node)`.
    pub(crate) fn mount(window: Window, strip: impl Fn(usize, TreeNode) -> TreeNode) -> Self {
        let mut strips = Strips::default();
        let mut root = box_node(window).label("window");
        for i in 0..STRIPS {
            root = root.child(strip(i, strips.next()));
        }
        Self::of(root, strips)
    }

    /// Mounts `window` over [`STRIPS`] rows that hold no strip, row `i` given by `row(i)` and
    /// labelled by [`ROW_LABELS`].
    pub(crate) fn of_rows(window: Window, row: impl Fn(usize) -> TreeNode) -> Self {
        let mut root = box_node(window).label("window");
        for (i, label) in ROW_LABELS.into_iter().enumerate() {
            root = root.child(row(i).label(label));
        }
        Self::of(root, Strips::default())
    }

    /// Mounts `root`, whose window is labelled `window`, over the strips `strips` handed out.
    pub(crate) fn of(root: TreeNode, strips: Strips) -> Self {
        let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
        let wakes = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&wakes);
        owner.set_on_need_visual_update(move || {
            counted.fetch_add(1, Ordering::Relaxed);
        });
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
            wakes,
        }
    }

    pub(crate) fn plain(window: Window) -> Self {
        Self::mount(window, |_, strip| strip)
    }

    /// Runs a frame and returns its layer tree.
    pub(crate) fn tree(&mut self) -> LayerTree {
        self.scene
            .run_frame(&mut self.owner)
            .expect("the frame succeeds")
            .expect("the frame paints")
    }

    /// Runs a frame and returns what it drew: see [`Self::drawn`].
    pub(crate) fn frame(&mut self) -> Vec<Rect<f64>> {
        let _ = self.tree();
        self.drawn()
    }

    /// Where every rect the scene holds stands in the window, in logical pixels and in paint
    /// order, and [`FLOOD`] for a fill of the whole canvas.
    pub(crate) fn drawn(&self) -> Vec<Rect<f64>> {
        let ratio = 1.0 / self.owner.device_pixel_ratio().get();
        let logical = Matrix4::scaling(ratio, ratio, 1.0);
        self.draw_list()
            .iter()
            .filter_map(|command| match &command.op {
                DrawOp::Rect { rect, .. } => {
                    Some(logical.transform_rect(&command.transform.transform_rect(rect)))
                }
                DrawOp::Paint { .. } => Some(FLOOD),
                _ => None,
            })
            .collect()
    }

    /// What the window shows at `at` with no frame: as [`Self::drawn`], of what is in the window.
    pub(crate) fn shown_at(&self, at: TrackTime) -> Vec<Rect<f64>> {
        let version = self.scene.version();
        let window = Rect::from_ltwh(0.0, 0.0, 100.0, 50.0);
        shown_commands(version, version.root(), at, |_| true)
            .iter()
            .filter_map(|shown| match &shown.command.op {
                DrawOp::Rect { rect, .. } => Some(shown.command.transform.transform_rect(rect)),
                _ => None,
            })
            .filter(|rect| rect.overlaps(&window))
            .collect()
    }

    /// Every draw command the scene holds, in paint order.
    pub(crate) fn draw_list(&self) -> DrawList {
        DrawList::of_scene(Some(self.scene.version()), |_| true)
    }

    /// How many nodes the scene holds.
    pub(crate) fn scene_nodes(&self) -> usize {
        self.scene.version().len()
    }

    /// The painter and the ordinal of each chunk, and of each effect (`true`), of the frame's own
    /// content, in paint order.
    pub(crate) fn entries(&self) -> Vec<(RenderId, u32, bool)> {
        let frame = self.owner.scene_frame_node().expect("a frame was painted");
        let node = self.scene.version().node(frame);
        node.expect("the scene holds the frame")
            .content()
            .entries()
            .iter()
            .filter_map(|entry| match entry {
                Entry::Chunk { chunk, .. } => Some((chunk.owner(), chunk.ordinal(), false)),
                Entry::Effect { owner, ordinal, .. } => Some((*owner, *ordinal, true)),
                Entry::Slot { .. } => None,
            })
            .collect()
    }

    /// Where the frame's own content places each boundary it slots, in paint order.
    pub(crate) fn placements(&self) -> Vec<Placement> {
        let version = self.scene.version();
        let frame = self.owner.scene_frame_node().expect("a frame was painted");
        let content = version.node(frame).expect("the scene holds it").content();
        (content.entries().iter())
            .filter_map(|entry| match entry {
                Entry::Slot { node, .. } => version.node(*node),
                _ => None,
            })
            .map(SceneNode::placement)
            .collect()
    }

    fn wakes(&self) -> usize {
        self.wakes.load(Ordering::Relaxed)
    }

    pub(crate) fn paints(&self) -> Vec<usize> {
        self.paints
            .iter()
            .map(|count| count.load(Ordering::Relaxed))
            .collect()
    }

    pub(crate) fn update_window(&mut self, update: impl FnOnce(&mut Window)) {
        update_render_object::<Window>(&mut self.owner, self.window, |window| {
            update(window);
            RenderUpdateImpact::PAINT
        });
    }

    pub(crate) fn set_sunk(&mut self, strip: usize, sunk: f64) {
        update_render_object::<Strip>(&mut self.owner, self.strips[strip], |strip| {
            strip.sunk = sunk;
            RenderUpdateImpact::PAINT
        });
    }

    pub(crate) fn set_rise(&mut self, strip: usize, rise: f64) {
        update_render_object::<Strip>(&mut self.owner, self.strips[strip], |strip| {
            strip.rise = rise;
            RenderUpdateImpact::PAINT
        });
    }
}

/// The bounds of strip `i` painted under `scroll`.
pub(crate) fn strip_at(i: u32, scroll: f64) -> Rect<f64> {
    let top = f64::from(i) * STRIP_HEIGHT - scroll;
    Rect::from_ltrb(0.0, top, 100.0, top + STRIP_HEIGHT)
}

/// A first paint leaves the strips below the window out of the scene, and a repaint of the
/// window does not paint them again.
#[test]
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
        vec![1; STRIPS],
        "every strip is clean, so the repaint of the window calls none",
    );
}

/// A scroll paints the strips that come into the clip and leaves out the ones that left it,
/// which gives the scene a first paint under that scroll gives.
#[test]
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

/// A hidden strip that owes a paint is measured, since its reach may have changed: one that
/// now reaches into the clip is painted and joins the scene, and one that still does not
/// stays out of it.
#[test]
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
    assert_eq!(
        stage.paints()[3],
        3,
        "its box is still below the clip, so it was measured and then painted"
    );

    stage.set_rise(3, 5.0);
    assert_eq!(
        stage.frame(),
        vec![strip_at(0, 0.0), strip_at(1, 0.0), strip_at(2, 0.0)],
        "drawing from y = 55, strip 3 is below the clip again and leaves the scene",
    );
    assert_eq!(stage.paints()[3], 4, "it was measured to learn that");

    stage.owner.mark_needs_paint(stage.window);
    let _ = stage.frame();
    assert_eq!(
        stage.paints()[3],
        4,
        "and its new reach is the one the next paint reads",
    );
}

/// Wraps the last strip in a repaint boundary.
fn last_in_a_boundary(i: usize, strip: TreeNode) -> TreeNode {
    if i == STRIPS - 1 {
        box_node(Mounted::new(RenderRepaintBoundary)).child(strip)
    } else {
        strip
    }
}

/// Wraps the third strip, the one the window's clip cuts in half, in a repaint boundary.
fn cut_in_a_boundary(i: usize, strip: TreeNode) -> TreeNode {
    if i == 2 {
        box_node(Mounted::new(RenderRepaintBoundary)).child(strip)
    } else {
        strip
    }
}

/// A pitch that puts every strip but the first farther below the clip than a repaint
/// boundary keeps its layer: 250 px, a viewport's default cache extent.
pub(crate) const FAR: f64 = 400.0;

/// A window whose strips stand [`FAR`] apart.
pub(crate) fn far() -> Window {
    Window {
        pitch: FAR,
        ..Window::new()
    }
}

/// The bounds of strip `i` of a [`far`] window under `scroll`.
fn far_at(i: u32, scroll: f64) -> Rect<f64> {
    let top = f64::from(i) * FAR - scroll;
    Rect::from_ltrb(0.0, top, 100.0, top + STRIP_HEIGHT)
}

/// A repaint boundary a clip hides by more than a viewport's cache extent is left out with
/// its layer, like any hidden child, and a scroll that brings it in places it again; one
/// nearer the clip keeps its layer, so a lazy list's rows laid out ahead of a scroll come
/// into view painted. Each scene is the one a first paint gives.
#[test]
pub(crate) fn a_hidden_repaint_boundary_is_left_out_with_its_layer() {
    let mut near = Stage::mount(Window::new(), last_in_a_boundary);
    let tree = near.tree();
    assert_eq!(
        layers_of(&tree, "Offset"),
        2,
        "30 px below the clip, the boundary keeps its layer: {:?}",
        inspect::layer_structure_with_depth(&tree),
    );

    let mut stage = Stage::mount(far(), last_in_a_boundary);
    let tree = stage.tree();
    assert_eq!(
        layers_of(&tree, "Offset"),
        1,
        "only the root's layer: {:?}",
        inspect::layer_structure_with_depth(&tree),
    );
    assert_eq!(stage.drawn(), vec![far_at(0, 0.0)]);

    stage.update_window(|window| window.scroll = 4.0 * FAR);
    let tree = stage.tree();
    assert_eq!(layers_of(&tree, "Offset"), 2, "the boundary is in view");
    let scrolled = stage.drawn();
    assert_eq!(
        scrolled,
        vec![strip_at(0, 0.0)],
        "the boundary's strip is painted in the boundary's own space",
    );
    let mut first = Stage::mount(
        Window {
            scroll: 4.0 * FAR,
            ..far()
        },
        last_in_a_boundary,
    );
    assert_eq!(scrolled, first.frame());

    stage.update_window(|window| window.scroll = 0.0);
    let tree = stage.tree();
    assert_eq!(
        layers_of(&tree, "Offset"),
        1,
        "scrolled back, it is left out again"
    );
    assert_eq!(stage.drawn(), vec![far_at(0, 0.0)]);
}

/// A change inside a repaint boundary that was left out is painted by the window above it,
/// since the boundary has no layer to serve it in: the strip is painted, and it joins the
/// scene once its ink reaches the clip.
#[test]
pub(crate) fn a_change_inside_a_hidden_repaint_boundary_is_painted_by_the_parent() {
    let mut stage = Stage::mount(far(), last_in_a_boundary);
    let _ = stage.frame();

    // Strip 4 is at 1600..1620: rising 10 px it still draws far below the clip.
    stage.set_rise(4, 10.0);
    assert_eq!(stage.frame(), vec![far_at(0, 0.0)]);
    assert_eq!(
        stage.paints(),
        vec![1, 1, 1, 1, 2],
        "the mark reached the window, which painted the changed strip and skipped the clean ones",
    );

    // Rising 1 580 px it draws from 20, inside the clip.
    stage.set_rise(4, 1580.0);
    let tree = stage.tree();
    assert_eq!(
        layers_of(&tree, "Offset"),
        2,
        "the boundary joins the scene"
    );
    let mut first = Stage::mount(far(), last_in_a_boundary);
    first.set_rise(4, 1580.0);
    assert_eq!(stage.drawn(), first.frame());
}

/// A repaint boundary painted twice in one content, hidden at one place and shown at the
/// other, is in the scene where it shows, whichever place comes first.
#[test]
pub(crate) fn a_boundary_left_out_at_one_place_is_placed_at_another() {
    for shape in [Shape::LastTwice, Shape::LastTwiceHiddenLast] {
        let mut stage = Stage::mount(Window::shaped(shape), last_in_a_boundary);
        let tree = stage.tree();
        assert_eq!(
            layers_of(&tree, "Offset"),
            2,
            "{shape:?}: the boundary is placed where it shows: {:?}",
            inspect::layer_structure_with_depth(&tree),
        );
        let shown = stage.drawn();
        assert_eq!(
            shown,
            vec![
                strip_at(0, 0.0),
                strip_at(1, 0.0),
                strip_at(2, 0.0),
                strip_at(0, 0.0),
            ],
            "{shape:?}",
        );
        stage.owner.mark_needs_paint(stage.window);
        assert_eq!(stage.frame(), shown, "{shape:?}, repainted");

        // A change inside it, painted by the frame that places it twice, shows: the serve
        // at the hidden place spent the strip's paint flag, so the serve that places it
        // keeps none of its old chunks.
        stage.set_rise(STRIPS - 1, 5.0);
        stage.owner.mark_needs_paint(stage.window);
        let mut first = Stage::mount(Window::shaped(shape), last_in_a_boundary);
        first.set_rise(STRIPS - 1, 5.0);
        assert_eq!(stage.frame(), first.frame(), "{shape:?}, changed inside");
    }
}

/// A row that holds a boundary in a boundary keeps the reach it last painted, which the
/// inner boundary's own paint moves: a scroll the next frame that hides the reach the row
/// kept, but not the ink as it is, walks the row again and keeps it in the scene.
#[test]
pub(crate) fn a_row_whose_boundary_moved_its_ink_is_walked_again() {
    let row = |i: usize, strip: TreeNode| {
        if i == 0 {
            box_node(Mounted::new(RenderOpacity::new(1.0))).child(
                box_node(Mounted::new(RenderRepaintBoundary))
                    .child(box_node(Mounted::new(RenderRepaintBoundary)).child(strip)),
            )
        } else {
            strip
        }
    };
    let mut stage = Stage::mount(far(), row);
    let _ = stage.frame();

    // The window repaints and keeps the row by the reach its outer boundary kept, then the
    // inner boundary is painted alone with its ink 1000 px lower.
    stage.update_window(|window| window.scroll = 5.0);
    stage.set_sunk(0, 1000.0);
    let _ = stage.frame();

    // The reach the row kept is now far above the clip; the ink is in it.
    stage.update_window(|window| window.scroll = 990.0);
    let tree = stage.tree();
    let mut first = Stage::mount(
        Window {
            scroll: 990.0,
            ..far()
        },
        row,
    );
    first.set_sunk(0, 1000.0);
    let expected = first.tree();
    assert_eq!(stage.drawn(), first.drawn());
    assert_eq!(
        inspect::layer_structure_with_depth(&tree),
        inspect::layer_structure_with_depth(&expected),
    );
}

/// A boundary served alone whose ink leaves the clip it sits under has its parent painted
/// on the next frame, which leaves it out; and one whose ink comes back is placed again.
#[test]
pub(crate) fn a_boundary_whose_ink_leaves_the_clip_is_left_out_by_the_next_frame() {
    let mut stage = Stage::mount(Window::new(), cut_in_a_boundary);
    let _ = stage.frame();
    let wakes = stage.wakes();

    // Strip 2 is at 40..60; sunk 400 px it draws at 440..460, far below the clip.
    stage.set_sunk(2, 400.0);
    let _ = stage.frame();
    assert!(
        stage.wakes() > wakes,
        "the paint that moved the boundary's reach asks for the next frame",
    );
    let tree = stage.tree();
    let mut first = Stage::mount(Window::new(), cut_in_a_boundary);
    first.set_sunk(2, 400.0);
    assert_eq!(stage.drawn(), first.frame());
    assert_eq!(
        layers_of(&tree, "Offset"),
        1,
        "the window's repaint left the boundary out: {:?}",
        inspect::layer_structure_with_depth(&tree),
    );

    // Back at 40..60, the change walks up to the window, which places the boundary again.
    stage.set_sunk(2, 0.0);
    let tree = stage.tree();
    assert_eq!(layers_of(&tree, "Offset"), 2);
    let mut first = Stage::mount(Window::new(), cut_in_a_boundary);
    assert_eq!(stage.drawn(), first.frame());
}

/// A window that repaints in the frame a boundary under it changes places the boundary by
/// the reach of its new paint, not of its last one, so the scene is the one a first paint of
/// the same state gives whichever way the two moves cross.
#[test]
pub(crate) fn a_boundary_that_changes_with_its_parent_is_placed_by_its_new_reach() {
    // (scroll, sunk): the scroll alone would keep the boundary in view and the sinking
    // alone would hide it, or the other way round.
    for (scroll, sunk) in [(15.0, 400.0), (15.0, 0.0), (-15.0, 300.0), (400.0, 390.0)] {
        let mut stage = Stage::mount(Window::new(), cut_in_a_boundary);
        let _ = stage.frame();
        stage.update_window(|window| window.scroll = scroll);
        stage.set_sunk(2, sunk);
        let tree = stage.tree();

        let mut first = Stage::mount(
            Window {
                scroll,
                ..Window::new()
            },
            cut_in_a_boundary,
        );
        first.set_sunk(2, sunk);
        let expected = first.tree();
        assert_eq!(stage.drawn(), first.drawn(), "scroll {scroll}, sunk {sunk}");
        assert_eq!(
            layers_of(&tree, "Offset"),
            layers_of(&expected, "Offset"),
            "scroll {scroll}, sunk {sunk}",
        );
        // A frame the change asked for, if any, keeps that scene.
        let settled = stage.scene.run_frame(&mut stage.owner);
        if settled.expect("the frame succeeds").is_some() {
            assert_eq!(stage.drawn(), first.drawn(), "scroll {scroll}, sunk {sunk}");
        }
    }
}

/// Only a clip that bounds the content's own space hides: under `Clip::None` and under a
/// transform inside the clip every strip stays in the scene.
#[test]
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
        assert_eq!(stage.paints(), vec![1; STRIPS], "{label}");
    }
}

/// A layer update below a hidden child finds no layer in the content to patch. The frame
/// still succeeds with the child left out, and the child shows the updated layer once a
/// scroll brings it into the clip.
#[test]
pub(crate) fn a_layer_update_under_a_hidden_child_shows_once_the_child_is_in_view() {
    let mut stage = Stage::mount(Window::new(), |i, strip| {
        if i == 4 {
            box_node(Mounted::new(RenderOpacity::new(0.5)))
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
    update_render_object::<Mounted<RenderOpacity>>(&mut stage.owner, opacity, |o| {
        o.update(&mut RenderOpacity::new(0.25))
    });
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
        stage.drawn(),
        vec![strip_at(2, 45.0), strip_at(3, 45.0), strip_at(4, 45.0)],
    );

    update_render_object::<Mounted<RenderOpacity>>(&mut stage.owner, opacity, |o| {
        o.update(&mut RenderOpacity::new(0.75))
    });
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
pub(crate) fn layers_of(tree: &LayerTree, kind: &str) -> usize {
    inspect::layer_structure_with_depth(tree)
        .iter()
        .filter(|(_, layer)| *layer == kind)
        .count()
}

/// A rounded clip hides as a rect clip does, and with `Clip::None` it hides nothing.
#[test]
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
#[test]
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

/// A layer update for a node below a hidden child, under a repaint boundary that holds the
/// content, has no layer to patch. The paint that serves it walks down to the node, so
/// the request is spent and the next update of the node is taken again. The request
/// reaches the owner from an update of the render object, from the owner's own mark or as a
/// mark a handle of the node left pending; each asks the host for a frame and forgets the
/// reaches kept over the node.
#[test]
pub(crate) fn a_layer_update_below_a_hidden_child_of_a_boundary_is_served_by_a_paint() {
    for route in [Route::Update, Route::Mark, Route::Handle] {
        a_layer_update_below_a_hidden_child_is_served(route);
    }
}
/// How a request for a composited-layer update reaches the owner.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Route {
    /// As the impact of an update of the render object.
    Update,
    /// By `PipelineOwner::mark_needs_composited_layer_update`.
    Mark,
    /// By a mark the node's invalidation handle leaves pending.
    Handle,
}

fn a_layer_update_below_a_hidden_child_is_served(route: Route) {
    let mut strips = Strips::default();
    let mut window = box_node(Window::new()).label("window");
    for i in 0..STRIPS {
        let strip = strips.next();
        window = window.child(if i == 4 {
            box_node(Tight::default()).child(
                box_node(Mounted::new(RenderOpacity::new(0.5)))
                    .label("opacity")
                    .child(strip),
            )
        } else {
            strip
        });
    }
    let mut stage = Stage::of(
        box_node(Mounted::new(RenderRepaintBoundary)).child(window),
        strips,
    );
    let shown = vec![strip_at(0, 0.0), strip_at(1, 0.0), strip_at(2, 0.0)];
    assert_eq!(stage.frame(), shown);
    assert_eq!(stage.paints(), [1, 1, 1, 1, 1]);

    let opacity = stage
        .labels
        .get("opacity")
        .expect("the opacity is labelled");
    for (alpha, paints) in [(0.25, 2), (0.75, 3)] {
        let wakes = stage.wakes();
        update_render_object::<Mounted<RenderOpacity>>(&mut stage.owner, opacity, |o| {
            let impact = o.update(&mut RenderOpacity::new(alpha));
            if route == Route::Update {
                impact
            } else {
                RenderUpdateImpact::NONE
            }
        });
        match route {
            Route::Update => {}
            Route::Mark => stage.owner.mark_needs_composited_layer_update(opacity),
            Route::Handle => stage
                .owner
                .local_render_invalidation_handle(opacity)
                .expect("the opacity is attached")
                .mark_needs_composited_layer_update()
                .expect("the owner is live"),
        }
        assert!(
            stage.wakes() > wakes,
            "the request asks the host for a frame ({route:?})",
        );
        assert_eq!(
            stage.frame(),
            shown,
            "strip 4 stays out of the scene ({route:?})",
        );
        assert_eq!(
            stage.paints(),
            [1, 1, 1, 1, paints],
            "the paint walked down to the opacity, and called no other strip \
             ({route:?})",
        );
    }

    stage.update_window(|window| window.scroll = 45.0);
    let tree = stage.tree();
    assert_eq!(
        inspect::opacity_alphas(&tree)
            .iter()
            .map(|alpha| (alpha * 100.0).round())
            .collect::<Vec<f64>>(),
        [75.0],
    );
}

/// An outer window over an inner one and one strip, 60 px apart; the inner one holds the
/// first five strips.
fn nested(outer: Window, inner: Window) -> Stage {
    nested_with(outer, inner, |_, strip| strip)
}

/// [`nested`], with inner strip `i` given by `strip(i, node)`.
fn nested_with(outer: Window, inner: Window, strip: impl Fn(usize, TreeNode) -> TreeNode) -> Stage {
    let mut strips = Strips::default();
    let mut inner = box_node(inner).label("inner");
    for i in 0..STRIPS {
        inner = inner.child(strip(i, strips.next()));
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
        sunk: 0.0,
        unplaced: false,
        anchored: false,
        flood: false,
        ruled: false,
        clipped: false,
        fails: false,
        by_ratio: false,
        stated: None,
        color: Color::rgb(255, 0, 0),
    }));
    Stage::of(root, strips)
}

/// A window's reach is what shows through its own clip: it is in the scene while its clip
/// is in view, whatever its children draw, and out of it once its clip is, however far its
/// children would reach without the clip.
#[test]
pub(crate) fn a_clipped_subtree_reaches_as_far_as_its_clip() {
    let mut stage = nested(Window::new(), Window::new());
    let tree = stage.tree();
    assert_eq!(
        stage.drawn(),
        vec![strip_at(0, 0.0), strip_at(1, 0.0), strip_at(2, 0.0)],
        "the inner window is in view, so its visible strips are in the scene",
    );
    let clips = layers_of(&tree, "ClipRect");
    assert_eq!(clips, 2, "{:?}", inspect::layer_structure_with_depth(&tree));

    // The inner window's box is now at -60..-10. Unclipped, its strips 3 and 4 would draw at
    // 0..40; its clip hides them, so the whole window is left out with its clip layer.
    stage.update_window(|window| window.scroll = 60.0);
    let tree = stage.tree();
    assert_eq!(stage.drawn(), vec![strip_at(0, 0.0)]);
    assert_eq!(
        layers_of(&tree, "ClipRect"),
        1,
        "{:?}",
        inspect::layer_structure_with_depth(&tree),
    );
}

/// A row that holds a repaint boundary is left out whole once an outer clip hides it, the
/// boundary's layer with it, and painted again with the boundary when a scroll brings it
/// back: the scroll view's case, a hidden row of a list whose rows hold boundaries.
#[test]
pub(crate) fn a_hidden_row_that_holds_a_repaint_boundary_is_left_out_whole() {
    let first_in_a_boundary = |i: usize, strip: TreeNode| {
        if i == 0 {
            box_node(Mounted::new(RenderRepaintBoundary)).child(strip)
        } else {
            strip
        }
    };
    let mut stage = nested_with(Window::new(), Window::new(), first_in_a_boundary);
    let tree = stage.tree();
    assert_eq!(
        layers_of(&tree, "Offset"),
        2,
        "the row's boundary is in view"
    );

    // The inner window's box is now at -700..-650, farther from the outer clip than a
    // boundary keeps its layer.
    stage.update_window(|window| window.scroll = 700.0);
    let tree = stage.tree();
    assert_eq!(stage.drawn(), Vec::<Rect<f64>>::new());
    assert_eq!(
        layers_of(&tree, "Offset"),
        1,
        "the inner window is left out with its boundary: {:?}",
        inspect::layer_structure_with_depth(&tree),
    );
    let mut first = nested_with(
        Window {
            scroll: 700.0,
            ..Window::new()
        },
        Window::new(),
        first_in_a_boundary,
    );
    let expected = first.tree();
    assert_eq!(
        inspect::layer_structure_with_depth(&tree),
        inspect::layer_structure_with_depth(&expected),
    );

    let paints = stage.paints();
    stage.owner.mark_needs_paint(stage.window);
    let _ = stage.frame();
    assert_eq!(
        stage.paints(),
        paints,
        "a repaint of the outer window skips the row"
    );

    stage.update_window(|window| window.scroll = 0.0);
    let tree = stage.tree();
    assert_eq!(
        layers_of(&tree, "Offset"),
        2,
        "scrolled back, the boundary is placed again"
    );
    assert_eq!(
        stage.drawn(),
        vec![strip_at(0, 0.0), strip_at(1, 0.0), strip_at(2, 0.0)],
    );
}

/// A clip hides through a child that does not clip: the strips of an unclipped group are
/// left out by the window above it, and the group keeps the reach of the strips it skipped,
/// so a scroll that brings them in paints the group again.
#[test]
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
        vec![1; STRIPS],
        "the group's repaint calls no clean strip",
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
#[test]
pub(crate) fn a_child_under_its_own_transform_is_not_hidden_by_where_it_was_laid_out() {
    let mut stage = Stage::mount(Window::new(), |i, strip| {
        if i == 4 {
            box_node(Mounted::new(RenderTransform::scale(1.0, 0.25))).child(strip)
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
    .child(box_node(Mounted::new(RenderTransform::scale(1.0, 0.25))).child(group));
    let mut stage = Stage::of(root, strips);
    assert_eq!(
        stage.frame().len(),
        STRIPS,
        "under the transform no clip above it hides a strip of the group",
    );
}

/// The decision is made where a parent has several children: an only child stays in the
/// scene though the clip hides it, and the second of two children is left out.
#[test]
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
#[test]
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

/// What the scene reads besides pixels pins the subtree that holds it: a hidden strip that
/// read its paint anchor stays, and a strip that starts to fill its canvas is no longer
/// skipped as the hidden rect it was. A repaint boundary is not such a thing: under a child
/// hidden farther than a boundary keeps its layer, it is left out with the child, layers
/// and all, and a scroll brings both back.
#[test]
pub(crate) fn a_hidden_child_the_scene_reads_besides_its_pixels_stays_in_it() {
    let mut stage = Stage::mount(far(), |i, strip| {
        if i == 4 {
            box_node(Mounted::new(RenderOpacity::new(0.5)))
                .child(box_node(Mounted::new(RenderRepaintBoundary)).child(strip))
        } else {
            strip
        }
    });
    let tree = stage.tree();
    assert_eq!(
        (layers_of(&tree, "Offset"), layers_of(&tree, "Opacity")),
        (1, 0),
        "the hidden row is left out with the boundary under it: {:?}",
        inspect::layer_structure_with_depth(&tree),
    );
    stage.update_window(|window| window.scroll = 4.0 * FAR);
    let tree = stage.tree();
    assert_eq!(
        (layers_of(&tree, "Offset"), layers_of(&tree, "Opacity")),
        (2, 1),
        "scrolled into view, the row and its boundary are placed: {:?}",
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

/// A strip that fills a clip of its own reaches its box and no farther, so the window's clip
/// leaves it out as it leaves out one that draws a rect there, painted before or measured.
///
/// Fails against a reach that asks the list no clip: a fill then reaches everywhere, and the
/// strip stays in every frame.
#[test]
pub(crate) fn a_strip_that_fills_a_clip_of_its_own_is_left_out() {
    let mut stage = Stage::plain(Window::new());
    let fills = |stage: &mut Stage, index: usize| {
        update_render_object::<Strip>(&mut stage.owner, stage.strips[index], |strip| {
            strip.flood = true;
            strip.clipped = true;
            RenderUpdateImpact::PAINT
        });
    };
    let shown = [strip_at(0, 0.0), strip_at(1, 0.0), strip_at(2, 0.0)];
    fills(&mut stage, 3);
    assert_eq!(stage.frame(), shown, "first painted out of the window");
    fills(&mut stage, 1);
    assert_eq!(
        stage.frame(),
        [shown[0], FLOOD, shown[2]],
        "in the window it stands in its place"
    );
    stage.update_window(|window| window.scroll = 45.0);
    assert_eq!(
        stage.frame(),
        [strip_at(2, 45.0), FLOOD, strip_at(4, 45.0)],
        "scrolled, one strip that fills its clip leaves and the other comes"
    );
}

/// A strip that rules a line as wide on any screen is not left out by where the line's points are: the
/// line reaches into the window from below it. One that clips the line to its box is, first measured
/// and then painted.
///
/// Red-check: take the box of the points for the reach of a painted run.
/// ```diff
/// src/pipeline/owner/paint.rs
///          FragmentOp::Run(list) => {
/// -            reach.add(Reach::of_run(list.extent_at_any_scale()));
/// +            reach.add(Reach::of_run(list.damage_extent()));
/// ```
#[test]
pub(crate) fn a_strip_that_rules_a_line_as_wide_on_any_screen_is_not_left_out() {
    let mut stage = Stage::plain(Window::new());
    let lines = |stage: &mut Stage, scroll: f64| {
        stage.update_window(|window| window.scroll = scroll);
        let _ = stage.tree();
        let drawn = stage.draw_list();
        (drawn.iter())
            .filter(|command| matches!(command.op, DrawOp::LineMesh { .. }))
            .count()
    };
    let rules = |stage: &mut Stage, clipped: bool| {
        update_render_object::<Strip>(&mut stage.owner, stage.strips[3], |strip| {
            strip.ruled = true;
            strip.clipped = clipped;
            RenderUpdateImpact::PAINT
        });
    };
    rules(&mut stage, false);
    assert_eq!(lines(&mut stage, 0.0), 1, "measured below the window");
    assert_eq!(lines(&mut stage, 1.0), 1, "painted below the window");
    rules(&mut stage, true);
    assert_eq!(lines(&mut stage, 0.0), 0, "measured under a clip");
    assert_eq!(lines(&mut stage, 45.0), 1, "in the window");
    assert_eq!(lines(&mut stage, 0.0), 0, "painted under a clip");
}

/// A child painted twice in one content, left out where it is hidden and shown where it is
/// not, keeps the layer of its own effect at the place it shows.
#[test]
pub(crate) fn a_child_left_out_at_one_place_is_painted_with_its_effect_at_another() {
    let mut stage = Stage::mount(Window::shaped(Shape::LastTwice), |i, strip| {
        if i == 4 {
            box_node(Mounted::new(RenderOpacity::new(0.5))).child(strip)
        } else {
            strip
        }
    });
    let tree = stage.tree();
    assert_eq!(
        stage.drawn(),
        vec![
            strip_at(0, 0.0),
            strip_at(1, 0.0),
            strip_at(2, 0.0),
            strip_at(0, 0.0),
        ],
        "strip 3 is below the clip; strip 4 shows at the top and not 400 px below",
    );
    assert_eq!(
        inspect::opacity_alphas(&tree)
            .iter()
            .map(|alpha| (alpha * 100.0).round())
            .collect::<Vec<f64>>(),
        [50.0],
    );
}

/// The place a child is left out at gives back the effect entries it took there, whichever
/// of its two paints that was: an update of the effect then patches the one layer that shows
/// and paints nothing. The child's ink lies too far from its box for its reach to be kept: the
/// first place is measured, and from there on only a paint answers for the child, one at the
/// place that shows and one taken out again where a clip hides it.
#[test]
pub(crate) fn an_effect_update_is_served_for_a_child_also_left_out_elsewhere() {
    const FAR: f64 = 5_000_000.0;
    for (shape, paints) in [
        (Shape::LastTwice, 1 + 1),
        (Shape::LastTwiceHiddenLast, 1 + 2),
    ] {
        let mut strips = Strips::default();
        let mut window = box_node(Window {
            lift: FAR,
            ..Window::shaped(shape)
        })
        .label("window");
        for i in 0..STRIPS {
            let strip = strips.next();
            window = window.child(if i == 4 {
                box_node(Mounted::new(RenderOpacity::new(0.5)))
                    .label("opacity")
                    .child(strip)
            } else {
                strip
            });
        }
        let mut stage = Stage::of(
            box_node(Mounted::new(RenderRepaintBoundary)).child(window),
            strips,
        );
        update_render_object::<Strip>(&mut stage.owner, stage.strips[4], |strip| {
            strip.sunk = FAR;
            RenderUpdateImpact::PAINT
        });
        let shown = stage.frame();
        assert_eq!(shown.last(), Some(&strip_at(0, 0.0)), "{shape:?}");
        let painted = stage.paints();
        assert_eq!(
            painted[4], paints,
            "{shape:?}: measured at its first place, and painted where no measure answered",
        );

        let opacity = stage
            .labels
            .get("opacity")
            .expect("the opacity is labelled");
        update_render_object::<Mounted<RenderOpacity>>(&mut stage.owner, opacity, |o| {
            o.update(&mut RenderOpacity::new(0.25))
        });
        let tree = stage.tree();
        assert_eq!(
            inspect::opacity_alphas(&tree)
                .iter()
                .map(|alpha| (alpha * 100.0).round())
                .collect::<Vec<f64>>(),
            [25.0],
            "{shape:?}"
        );
        assert_eq!(stage.drawn(), shown, "{shape:?}");
        assert_eq!(
            stage.paints(),
            painted,
            "{shape:?}: the update paints nothing"
        );
    }
}

/// A child whose paint sets the canvas transform outright draws where it chose, not where
/// it was put, so the place it is put at hides nothing of it: it is painted there again and
/// its picture stays in the scene.
#[test]
pub(crate) fn a_child_that_replaces_the_canvas_transform_is_never_left_out() {
    let mut stage = Stage::plain(Window::new());
    update_render_object::<Strip>(&mut stage.owner, stage.strips[4], |strip| {
        strip.unplaced = true;
        RenderUpdateImpact::PAINT
    });
    let at_the_top = strip_at(0, 0.0);
    assert_eq!(
        stage.frame(),
        vec![
            strip_at(0, 0.0),
            strip_at(1, 0.0),
            strip_at(2, 0.0),
            at_the_top
        ],
        "strip 4 is put below the clip and draws at the content's top",
    );

    stage.update_window(|window| window.scroll = -100.0);
    assert_eq!(
        stage.frame(),
        vec![at_the_top],
        "moved further below, it still draws at the top; the others left the clip",
    );
    assert_eq!(
        stage.paints()[4],
        3,
        "measured once in vain, it is painted at each place it is put"
    );
}

/// A reach is the extent of ink recorded at one pixel ratio: at another every recording is
/// made again, and a clean hidden strip whose ink depends on the ratio is painted to learn
/// where it reaches now.
#[test]
pub(crate) fn a_pixel_ratio_change_forgets_the_reaches_of_the_old_recordings() {
    let mut stage = Stage::plain(Window::new());
    update_render_object::<Strip>(&mut stage.owner, stage.strips[3], |strip| {
        strip.by_ratio = true;
        RenderUpdateImpact::PAINT
    });
    let shown = vec![strip_at(0, 0.0), strip_at(1, 0.0), strip_at(2, 0.0)];
    assert_eq!(stage.frame(), shown);

    stage.owner.set_device_pixel_ratio(
        flui_foundation::geometry::DevicePixelRatio::try_new(2.0).expect("2 is a pixel ratio"),
    );
    assert_eq!(
        stage.frame(),
        vec![
            strip_at(0, 0.0),
            strip_at(1, 0.0),
            strip_at(2, 0.0),
            Rect::from_ltrb(0.0, 30.0, 100.0, 80.0),
        ],
        "at ratio 2 strip 3 draws from y = 30, inside the clip",
    );
}

/// A clip hides ink that starts more than a unit past it, however many device pixels a unit is
/// (ADR-0539).
///
/// Fails against an edge as wide as a device pixel: at half a pixel to a unit, strip 3 stays from
/// 1.5 units below the clip.
#[test]
pub(crate) fn a_clip_hides_what_is_a_unit_past_it_at_every_pixel_ratio() {
    let mut stage = Stage::plain(Window::new());
    let within = vec![strip_at(0, 0.0), strip_at(1, 0.0), strip_at(2, 0.0)];
    for ratio in [0.5, 1.0, 2.0] {
        stage.owner.set_device_pixel_ratio(
            flui_foundation::geometry::DevicePixelRatio::try_new(ratio).expect("a pixel ratio"),
        );
        stage.set_rise(3, 8.5);
        assert_eq!(stage.frame(), within, "from y = 51.5 at a ratio of {ratio}");
        stage.set_rise(3, 9.5);
        let mut near = within.clone();
        near.push(Rect::from_ltrb(0.0, 50.5, 100.0, 80.0));
        assert_eq!(stage.frame(), near, "from y = 50.5 at a ratio of {ratio}");
    }
}

/// Gives each child a tight 100 x 20 box at its own origin, so a child is where a relayout
/// starts.
#[derive(Debug, Default)]
struct Tight {
    /// Whether it draws a strip of its own before its children and one a strip lower after
    /// them.
    inked: bool,
    /// How far up a transform scope around the children moves them, when it opens one.
    lift: Option<f64>,
    /// The map of a transform scope around the children, when it opens one and `lift` opens
    /// none.
    mapped: Option<Matrix4>,
    /// The map of a transform effect of its own, when it has one.
    moved: Option<Matrix4>,
}

impl flui_foundation::inspect::Inspect for Tight {
    fn kind(&self) -> &'static str {
        "Tight"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for Tight {
    type Arity = Variable;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        let size = Size::new(100.0, STRIP_HEIGHT);
        for i in 0..ctx.child_count() {
            let _ = ctx.layout_child(i, BoxConstraints::tight(size))?;
            ctx.position_child(i, Offset::ZERO);
        }
        Ok(ctx.constrain(size))
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Variable>) {
        let own = |ctx: &mut PaintContext<'_, Variable>, row: u32| {
            if self.inked {
                ctx.canvas()
                    .draw_rect(strip_at(row, 0.0), &Paint::fill(Color::rgb(0, 0, 255)));
            }
        };
        own(ctx, 0);
        let children = |ctx: &mut PaintContext<'_, Variable>| {
            for i in 0..ctx.child_count() {
                ctx.paint_child(i);
            }
        };
        match self.lift {
            Some(lift) => ctx.with_transform(
                PaintTransform::at_rest(Matrix4::translation(0.0, -lift, 0.0)),
                children,
            ),
            None => match self.mapped {
                Some(map) => ctx.with_transform(PaintTransform::at_rest(map), children),
                None => children(ctx),
            },
        }
        own(ctx, 1);
    }

    fn paint_effects(&self, _size: Size) -> Option<PaintEffects> {
        self.moved
            .map(|map| PaintEffects::NONE.with_transform(PaintTransform::at_rest(map)))
    }

    fn hit_test(&self, _ctx: &mut BoxHitTestContext<'_, Variable, BoxParentData>) -> bool {
        false
    }
}

/// A hidden child whose scope the scene reads besides its pixels, or whose ink a transform
/// scope moves, stays in the scene; under a plain parent the same child is left out.
#[test]
pub(crate) fn a_hidden_child_stays_under_a_scope_that_pins_or_moves_it() {
    type Wrap = fn() -> TreeNode;
    let cases: [(&str, Wrap, Option<&str>); 7] = [
        ("a plain parent", || box_node(Tight::default()), None),
        (
            "a transform scope",
            || {
                box_node(Tight {
                    lift: Some(40.0),
                    ..Tight::default()
                })
            },
            Some("Transform"),
        ),
        (
            "a leader",
            || box_node(Mounted::new(RenderLeaderLayer::new(LayerLink::new()))),
            Some("Leader"),
        ),
        (
            "a follower",
            || box_node(Mounted::new(RenderFollowerLayer::new(LayerLink::new()))),
            Some("Follower"),
        ),
        (
            "an annotated region",
            || box_node(Mounted::new(RenderAnnotatedRegion::new(Arc::new(7_u32)))),
            Some("AnnotatedRegion"),
        ),
        (
            "a shader mask",
            || {
                box_node(Mounted::new(RenderShaderMask::new(Shader::solid(
                    Color::rgb(0, 0, 255),
                ))))
            },
            Some("ShaderMask"),
        ),
        (
            "a backdrop filter",
            || {
                box_node(Mounted::new(RenderBackdropFilter::new(ImageFilter::blur(
                    FilterLength::new(2.0),
                ))))
            },
            Some("BackdropFilter"),
        ),
    ];
    for (name, wrap, layer) in cases {
        let mut stage = Stage::mount(Window::new(), |i, strip| {
            if i == 4 { wrap().child(strip) } else { strip }
        });
        let tree = stage.tree();
        let strips = stage.drawn().len();
        match layer {
            None => assert_eq!(strips, 3, "{name} leaves strip 4 out"),
            Some(kind) => {
                assert_eq!(strips, 4, "{name} keeps strip 4 in the scene");
                assert_eq!(layers_of(&tree, kind), 1, "{name} keeps its layer");
            }
        }
    }
}

/// A hidden child that a layout made taller, with no mark for paint of its own, is measured
/// to learn where it reaches now, and painted when that shows.
#[test]
pub(crate) fn a_hidden_child_a_layout_grew_is_painted_again() {
    let mut stage = Stage::plain(Window::new());
    let shown = vec![strip_at(0, 0.0), strip_at(1, 0.0), strip_at(2, 0.0)];
    assert_eq!(stage.frame(), shown);
    assert_eq!(stage.paints(), [1, 1, 1, 1, 1]);

    update_render_object::<Window>(&mut stage.owner, stage.window, |window| {
        window.stretch = 65.0;
        RenderUpdateImpact::LAYOUT
    });
    assert_eq!(
        stage.frame(),
        vec![
            strip_at(0, 0.0),
            strip_at(1, 0.0),
            strip_at(2, 0.0),
            Rect::from_ltrb(0.0, 35.0, 100.0, 100.0),
        ],
        "strip 4 is 65 tall and draws from y = 35",
    );
    assert_eq!(
        stage.paints(),
        [1, 1, 1, 1, 3],
        "the others were laid out as before and are not called, strip 4 is measured and then painted",
    );
}

/// A refused patch is a paint of its boundary, so a boundary below it is
/// placed by the reach it has after the pass (ADR-0490 §2). `mover` opens the
/// cull over `outer`, whose own patch, served alone, keeps the reach its record
/// had while the ink of the boundary inside it grew into the clip.
#[test]
pub(crate) fn a_boundary_below_a_refused_patch_is_placed_by_the_reach_it_has() {
    let mount = |moved: Option<Matrix4>, rise: f64, alpha: f64| {
        let mut strips = Strips::default();
        let shown = strips.next();
        let inner = box_node(Mounted::new(RenderRepaintBoundary)).child(strips.next());
        let outer = box_node(Mounted::new(RenderRepaintBoundary)).child(
            box_node(Mounted::new(RenderOpacity::new(alpha)))
                .label("fade")
                .child(inner),
        );
        let mover = box_node(Tight {
            moved,
            ..Tight::default()
        })
        .label("mover")
        .child(outer);
        let window = box_node(Window {
            pitch: 1000.0,
            ..Window::new()
        })
        .label("window")
        .child(shown)
        .child(mover);
        let mut stage = Stage::of(
            box_node(Mounted::new(RenderRepaintBoundary)).child(window),
            strips,
        );
        if rise > 0.0 {
            stage.set_rise(1, rise);
        }
        stage
    };
    // The ink grows in the pass that patches and refuses, or a frame earlier.
    for earlier in [true, false] {
        let mut stage = mount(Some(Matrix4::IDENTITY), 0.0, 0.5);
        let _ = stage.frame();
        stage.set_rise(1, 1000.0);
        if earlier {
            let _ = stage.frame();
        }
        let fade = stage.labels.get("fade").expect("the opacity is labelled");
        update_render_object::<Mounted<RenderOpacity>>(&mut stage.owner, fade, |o| {
            o.update(&mut RenderOpacity::new(0.25))
        });
        let mover = stage.labels.get("mover").expect("the mover is labelled");
        update_render_object::<Tight>(&mut stage.owner, mover, |tight| {
            tight.moved = None;
            RenderUpdateImpact::COMPOSITED_LAYER_UPDATE
        });
        let drawn = stage.frame();
        let mut first = mount(None, 1000.0, 0.25);
        assert_eq!(drawn, first.frame(), "earlier: {earlier}");
    }
}

/// When a [`Faulty`] fails its layout.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Fails {
    Never,
    /// Before it lays out a child.
    BeforeChildren,
    /// After it laid out every child.
    AfterChildren,
}

/// Draws a strip of its own, lays its children out `lift` px taller than one, and fails its
/// layout when `fails` says.
#[derive(Debug)]
struct Faulty {
    lift: f64,
    fails: Fails,
}

impl Faulty {
    fn sound() -> Self {
        Self {
            lift: 0.0,
            fails: Fails::Never,
        }
    }

    fn failure() -> flui_rendering::RenderError {
        flui_rendering::RenderError::invalid_geometry("Faulty", "the fixture fails its layout")
    }
}

impl flui_foundation::inspect::Inspect for Faulty {
    fn kind(&self) -> &'static str {
        "Faulty"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for Faulty {
    type Arity = Variable;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        if self.fails == Fails::BeforeChildren {
            return Err(Self::failure());
        }
        // Not tight, so a child is laid out only when this node is.
        let taller = BoxConstraints::new(0.0, 100.0, STRIP_HEIGHT + self.lift, f64::INFINITY);
        for i in 0..ctx.child_count() {
            let _ = ctx.layout_child(i, taller)?;
            ctx.position_child(i, Offset::ZERO);
        }
        if self.fails == Fails::AfterChildren {
            return Err(Self::failure());
        }
        Ok(ctx.constrain(Size::new(100.0, STRIP_HEIGHT)))
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Variable>) {
        ctx.canvas().draw_rect(
            Rect::from_ltrb(0.0, 0.0, 100.0, STRIP_HEIGHT),
            &Paint::fill(Color::rgb(0, 255, 0)),
        );
        for i in 0..ctx.child_count() {
            ctx.paint_child(i);
        }
    }

    fn hit_test(&self, _ctx: &mut BoxHitTestContext<'_, Variable, BoxParentData>) -> bool {
        false
    }
}

/// A strip no stage counts the paints of.
fn loose_strip() -> TreeNode {
    box_node(Strip {
        paints: Arc::new(AtomicUsize::new(0)),
        rise: 0.0,
        sunk: 0.0,
        unplaced: false,
        anchored: false,
        flood: false,
        ruled: false,
        clipped: false,
        fails: false,
        by_ratio: false,
        stated: None,
        color: Color::rgb(255, 0, 0),
    })
}

/// Runs frames until one succeeds, and returns its pictures, how many failed, and whether
/// the last one that failed asked the host for a frame. The window is marked for paint after
/// a failure, as a host's next frame would be asked for.
fn frame_after_failures(stage: &mut Stage) -> (Vec<Rect<f64>>, usize, bool) {
    let mut failed = 0;
    let mut woke = false;
    loop {
        let wakes = stage.wakes();
        match stage.scene.run_frame(&mut stage.owner) {
            Ok(tree) => {
                assert!(tree.is_some(), "the frame paints");
                return (stage.drawn(), failed, woke);
            }
            Err(_) => failed += 1,
        }
        woke = stage.wakes() > wakes;
        assert!(
            failed < 16,
            "a failing layout is poisoned after its retries"
        );
        stage.owner.mark_needs_paint(stage.window);
    }
}

/// A layout that fails after it laid out a descendant owes the paint of that descendant: the
/// hidden child above it is walked by the next paint, not skipped by the reach it had.
#[test]
pub(crate) fn a_layout_that_fails_below_a_hidden_child_still_owes_its_paint() {
    let mut stage = Stage::mount(Window::new(), |i, strip| {
        if i == 3 {
            box_node(Tight::default()).child(box_node(Faulty::sound()).label("faulty").child(strip))
        } else {
            strip
        }
    });
    let shown = vec![strip_at(0, 0.0), strip_at(1, 0.0), strip_at(2, 0.0)];
    assert_eq!(stage.frame(), shown);

    let faulty = stage.labels.get("faulty").expect("the fixture is labelled");
    update_render_object::<Faulty>(&mut stage.owner, faulty, |faulty| {
        faulty.lift = 30.0;
        faulty.fails = Fails::AfterChildren;
        RenderUpdateImpact::LAYOUT
    });
    let (pictures, failed, woke) = frame_after_failures(&mut stage);
    assert!(failed > 0, "the layout failed at least once");
    assert!(
        woke,
        "the frame that gave the layout up asked for the one that paints what it laid out",
    );
    assert_eq!(
        pictures,
        vec![
            strip_at(0, 0.0),
            strip_at(1, 0.0),
            strip_at(2, 0.0),
            strip_at(3, 0.0),
            Rect::from_ltrb(0.0, 30.0, 100.0, 80.0),
        ],
        "strip 3 was laid out 30 taller before the layout failed, and reaches into the clip",
    );

    // A new request finds the layout given up and fails it again, without failing the frame.
    update_render_object::<Faulty>(&mut stage.owner, faulty, |faulty| {
        faulty.lift = 20.0;
        RenderUpdateImpact::LAYOUT
    });
    let wakes = stage.wakes();
    let pictures = stage.frame();
    assert_eq!(
        pictures,
        vec![
            strip_at(0, 0.0),
            strip_at(1, 0.0),
            strip_at(2, 0.0),
            strip_at(3, 0.0),
            Rect::from_ltrb(0.0, 40.0, 100.0, 80.0),
        ],
        "strip 3 was laid out again, 20 taller, before the layout failed once more",
    );
    assert!(
        stage.wakes() > wakes,
        "the layout that failed again asked for a frame for its paint",
    );
}

/// A hidden group stays in the scene while something under it draws nothing because it was not
/// laid out: where it would draw is not known, and the reach a child had before it lost its
/// layout is not read for it. One that draws nothing because it is transparent hides the group
/// no less, until it is seen again.
#[test]
pub(crate) fn a_hidden_group_stays_while_a_child_of_it_is_not_laid_out() {
    let shown = vec![strip_at(0, 0.0), strip_at(1, 0.0), strip_at(2, 0.0)];
    let with_group = vec![
        strip_at(0, 0.0),
        strip_at(1, 0.0),
        strip_at(2, 0.0),
        strip_at(4, 0.0),
    ];

    for alpha in [0.5, 0.0] {
        let mut stage = Stage::mount(Window::new(), |i, strip| {
            if i == 4 {
                box_node(Tight::default()).child(
                    box_node(Faulty::sound()).child(
                        box_node(Mounted::new(RenderOpacity::new(alpha)))
                            .label("opacity")
                            .child(strip),
                    ),
                )
            } else {
                strip
            }
        });
        assert_eq!(stage.frame(), shown, "under an opacity of {alpha}");
        stage.set_rise(4, 60.0);
        let risen = Rect::from_ltrb(0.0, 20.0, 100.0, 100.0);
        // The group is one child of the window: its own strip comes with what rose.
        let seen = [&shown[..], &[strip_at(4, 0.0), risen]].concat();
        if alpha > 0.0 {
            assert_eq!(stage.frame(), seen);
        }
        let opacity = stage.labels.get("opacity").expect("it is labelled");
        update_render_object::<Mounted<RenderOpacity>>(&mut stage.owner, opacity, |o| {
            o.update(&mut RenderOpacity::new(0.25))
        });
        assert_eq!(
            stage.frame(),
            seen,
            "seen again after an opacity of {alpha}"
        );
    }

    let mut stage = Stage::mount(Window::new(), |i, strip| {
        if i == 4 {
            box_node(Tight::default()).child(
                box_node(Faulty::sound())
                    .label("faulty")
                    .child(strip)
                    .child(loose_strip().label("second")),
            )
        } else {
            strip
        }
    });
    assert_eq!(stage.frame(), shown, "laid out, the group is hidden whole");
    let faulty = stage.labels.get("faulty").expect("the fixture is labelled");
    let second = stage.labels.get("second").expect("the strip is labelled");
    update_render_object::<Strip>(&mut stage.owner, second, |_| RenderUpdateImpact::LAYOUT);
    update_render_object::<Faulty>(&mut stage.owner, faulty, |faulty| {
        faulty.fails = Fails::BeforeChildren;
        RenderUpdateImpact::LAYOUT
    });
    let (pictures, failed, _) = frame_after_failures(&mut stage);
    assert!(failed > 0, "the layout failed at least once");
    assert_eq!(
        pictures, with_group,
        "the second strip owes a layout, so where it would draw is not known",
    );
}

/// Under no clip a parent takes no mark before a child, so its runs around a child that
/// draws nothing stay one picture. Under a clip each child is preceded by a mark, which
/// seals the parent's run: the same parent yields two.
#[test]
pub(crate) fn a_parent_under_no_clip_seals_no_run_for_a_child() {
    let framed = || {
        box_node(Tight {
            inked: true,
            ..Tight::default()
        })
        .child(box_node(Tight::default()))
        .child(box_node(Tight::default()))
    };
    let mut open = Stage::of(framed().label("window"), Strips::default());
    let pictures = |stage: &mut Stage| layers_of(&stage.tree(), "Picture");
    assert_eq!(pictures(&mut open), 1);
    assert_eq!(open.drawn(), [strip_at(0, 0.0), strip_at(1, 0.0)]);

    let mut strips = Strips::default();
    let clipped = box_node(Window::new())
        .label("window")
        .child(framed())
        .child(strips.next());
    let mut clipped = Stage::of(clipped, strips);
    assert_eq!(
        pictures(&mut clipped),
        2 + 1,
        "the parent's and the strip's"
    );
    assert_eq!(
        clipped.drawn(),
        [strip_at(0, 0.0), strip_at(1, 0.0), strip_at(1, 0.0)],
    );
}

/// A transform effect that comes or goes by a composited-layer update alone opens or closes
/// the cull below it, and with that where a parent of several children cuts its runs. The
/// parent owes no paint, and still records its runs again: the scene after each update is the
/// one a first paint of that tree produces.
#[test]
pub(crate) fn a_transform_effect_that_comes_or_goes_cuts_the_runs_below_it_again() {
    let mount = |moved: Option<Matrix4>| {
        let mut strips = Strips::default();
        let framed = box_node(Tight {
            inked: true,
            ..Tight::default()
        })
        .child(box_node(Tight::default()))
        .child(box_node(Tight::default()));
        let mover = box_node(Tight {
            moved,
            ..Tight::default()
        })
        .label("mover")
        .child(framed);
        let window = box_node(Window::new())
            .label("window")
            .child(mover)
            .child(strips.next());
        Stage::of(
            box_node(Mounted::new(RenderRepaintBoundary)).child(window),
            strips,
        )
    };
    let scene = |stage: &mut Stage| (layers_of(&stage.tree(), "Picture"), stage.drawn());
    let cut = scene(&mut mount(None));
    let right = Some(Matrix4::translation(5.0, 0.0, 0.0));
    let whole = scene(&mut mount(right));
    assert_eq!(
        (cut.0, whole.0),
        (3, 2),
        "premise: under the clip the parent's two runs are two pictures, under the transform one",
    );

    let mut stage = mount(None);
    assert_eq!(scene(&mut stage), cut);
    let mover = stage.labels.get("mover").expect("the mover is labelled");
    for (moved, first) in [(right, &whole), (None, &cut), (right, &whole)] {
        update_render_object::<Tight>(&mut stage.owner, mover, |tight| {
            tight.moved = moved;
            RenderUpdateImpact::COMPOSITED_LAYER_UPDATE
        });
        assert_eq!(&scene(&mut stage), first, "moved by {moved:?}");
    }
}

/// A clip declared as an effect narrows nothing: a composited-layer update replaces it
/// without a paint, so no child is left out for it, and one that widens it shows the
/// children it hid with none of them painted again.
#[test]
pub(crate) fn a_clip_that_is_an_effect_leaves_no_child_out() {
    let mut strips = Strips::default();
    let mut window = box_node(Window {
        clip: Clip::None,
        ..Window::new()
    })
    .label("window");
    for _ in 0..STRIPS {
        window = window.child(strips.next());
    }
    let narrow = Rect::from_ltrb(0.0, 0.0, 100.0, 30.0);
    let root = box_node(Mounted::new(RenderRepaintBoundary)).child(
        box_node(Mounted::new(RenderClipRect::of(
            RectClip(Some(narrow)),
            Clip::HardEdge,
        )))
        .label("clip")
        .child(window),
    );
    let mut stage = Stage::of(root, strips);
    let every: Vec<Rect<f64>> = (0..5).map(|i| strip_at(i, 0.0)).collect();
    let tree = stage.tree();
    assert_eq!(stage.drawn(), every, "every strip is in the scene");
    assert_eq!(inspect::clip_rects(&tree).first(), Some(&narrow));
    assert_eq!(stage.paints(), [1, 1, 1, 1, 1]);

    let clip = stage.labels.get("clip").expect("the clip is labelled");
    update_render_object::<Mounted<RenderClipRect>>(&mut stage.owner, clip, |clip| {
        clip.update(&mut RenderClipRect::of(
            RectClip(Some(Rect::from_ltrb(0.0, 0.0, 100.0, 100.0))),
            Clip::HardEdge,
        ))
    });
    let wide = Rect::from_ltrb(0.0, 0.0, 100.0, 100.0);
    let tree = stage.tree();
    assert_eq!(stage.drawn(), every);
    assert_eq!(
        inspect::clip_rects(&tree).first(),
        Some(&wide),
        "the scene clips to the wider rect"
    );
    assert_eq!(
        stage.paints(),
        [1, 1, 1, 1, 1],
        "the wider clip is a layer update: no strip is painted for it",
    );
}

/// A paint pass that unwinds forgets every reach, not only those of the children it reached:
/// it cleared their paint flags and took a layer request no commit applied, and the pass
/// after it has to walk to them again.
#[test]
pub(crate) fn a_paint_that_unwinds_forgets_every_reach() {
    let mut strips = Strips::default();
    let mut window = box_node(Window {
        scroll: 45.0,
        ..Window::new()
    })
    .label("window");
    for i in 0..STRIPS {
        let strip = strips.next();
        window = window.child(if i == 0 {
            box_node(Tight::default()).child(
                box_node(Mounted::new(RenderOpacity::new(0.5)))
                    .label("opacity")
                    .child(strip),
            )
        } else {
            strip
        });
    }
    let mut stage = Stage::of(
        box_node(Mounted::new(RenderRepaintBoundary)).child(window),
        strips,
    );
    let shown = vec![strip_at(2, 45.0), strip_at(3, 45.0), strip_at(4, 45.0)];
    assert_eq!(stage.frame(), shown);
    assert_eq!(stage.paints(), [1, 1, 1, 1, 1]);

    let opacity = stage
        .labels
        .get("opacity")
        .expect("the opacity is labelled");
    update_render_object::<Mounted<RenderOpacity>>(&mut stage.owner, opacity, |o| {
        o.update(&mut RenderOpacity::new(0.25))
    });
    update_render_object::<Strip>(&mut stage.owner, stage.strips[3], |_| {
        RenderUpdateImpact::PAINT
    });
    flui_rendering::testing::unwind::unwinds_under(
        flui_rendering::testing::unwind::PATCH_STAGED,
        || stage.scene.run_frame(&mut stage.owner),
    );
    assert_eq!(
        stage.paints(),
        [2, 1, 1, 2, 1],
        "the pass painted the hidden strip 0 for its opacity and the marked strip, then unwound",
    );

    let (pictures, _, _) = frame_after_failures(&mut stage);
    assert_eq!(pictures, shown);
    assert_eq!(
        stage.paints(),
        [3, 2, 2, 3, 2],
        "the retry walked every strip, the hidden ones included",
    );

    update_render_object::<Mounted<RenderOpacity>>(&mut stage.owner, opacity, |o| {
        o.update(&mut RenderOpacity::new(0.75))
    });
    assert_eq!(stage.frame(), shown);
    assert_eq!(
        stage.paints()[0],
        4,
        "the opacity's request was spent by the retry, so the next one is taken",
    );
}

/// The children a clip hides are the same under every map above the clip, and wherever the map
/// stands: around the clip in the paint of a node above it, as that node's effect, or above a
/// repaint boundary (ADR-0539).
///
/// Fails against an edge as wide as a device pixel is under the map: one that shrinks, turns or
/// shears keeps a strip the unmapped clip hides, an effect keeps every strip, and a repaint boundary
/// between the map and the clip hides again what the map kept.
#[test]
pub(crate) fn a_map_above_a_clip_changes_none_of_the_children_it_hides() {
    #[derive(Clone, Copy, Debug)]
    enum Stands {
        Painted,
        Effect,
        AboveABoundary,
    }
    let frame = |map: Matrix4, stands: Stands, scroll: f64| {
        let mut strips = Strips::default();
        let mut window = box_node(Window {
            scroll,
            ..Window::new()
        })
        .label("window");
        for _ in 0..STRIPS {
            window = window.child(strips.next());
        }
        let map = Some(map);
        let above = box_node(match stands {
            Stands::Painted => Tight {
                mapped: map,
                ..Tight::default()
            },
            Stands::Effect | Stands::AboveABoundary => Tight {
                moved: map,
                ..Tight::default()
            },
        });
        let below = match stands {
            Stands::Painted | Stands::Effect => window,
            Stands::AboveABoundary => box_node(Mounted::new(RenderRepaintBoundary)).child(window),
        };
        Stage::of(above.child(below), strips).frame()
    };
    for (scroll, strips, why) in [
        (17.0, 2, "strip 2 starts 3 units below the 100 x 20 clip"),
        (18.8, 2, "strip 2 starts 1.2 units below it"),
        (19.5, 3, "strip 2 starts half a unit below it"),
    ] {
        for map in [
            Matrix4::IDENTITY,
            Matrix4::scaling(0.25, 0.25, 1.0),
            Matrix4::scaling(1.0, 0.25, 1.0),
            Matrix4::scaling(4.0, 4.0, 1.0),
            Matrix4::rotation_z(std::f64::consts::FRAC_PI_4),
            Matrix4::skew_2d(0.0, std::f64::consts::FRAC_PI_4),
        ] {
            let expected: Vec<_> = (0..strips)
                .map(|i| map.transform_rect(&strip_at(i, scroll)))
                .collect();
            for stands in [Stands::Painted, Stands::Effect, Stands::AboveABoundary] {
                let drawn = frame(map, stands, scroll);
                // The scene composes a strip's place out of the maps above it, one after another.
                let near = |(a, b): (&Rect<f64>, &Rect<f64>)| {
                    a.min.distance(b.min) < 1e-9 && a.max.distance(b.max) < 1e-9
                };
                assert!(
                    drawn.len() == expected.len() && drawn.iter().zip(&expected).all(near),
                    "{why}, {stands:?} under {map:?}: {drawn:?}, not {expected:?}"
                );
            }
        }
    }
}
