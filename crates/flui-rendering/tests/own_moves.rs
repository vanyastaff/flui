//! A plain move of a whole node is its place (`RenderObject::own_move`): the picture, the
//! coordinates and what a paint anchor reads are those of the same move as a transform layer.

use std::cell::Cell;
use std::rc::Rc;

use flui_foundation::geometry::{Matrix4, Offset, Point, Rect, Size};
use flui_foundation::{Leaf, Single};
use flui_layer::TrackTime;
use flui_objects::{RenderClipRect, RenderPadding, RenderPaintAnchor, RenderRepaintBoundary};
use flui_painting::paint::{Clip, Paint};
use flui_painting::styling::Color;
use flui_rendering::RenderResult;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::context::{BoxLayoutContext, PaintAnchor, PaintContext};
use flui_rendering::layout::Mounted;
use flui_rendering::parent_data::BoxParentData;
use flui_rendering::testing::{FrameRun, Probe, RenderTester, TreeNode, box_node};
use flui_rendering::traits::{PaintClip, PaintEffects, PaintTransform, RenderBox};

const BY: Offset = Offset::new(30.0, 7.0);

/// Fills its box, lays its child out at (5, 5), and is shown moved by `by`, in a layer or not.
#[derive(Clone, Debug)]
struct Moves {
    by: Offset,
    in_a_layer: bool,
    clip: Option<Rect>,
}

impl Moves {
    const fn new(in_a_layer: bool) -> Self {
        Self {
            by: BY,
            in_a_layer,
            clip: None,
        }
    }
}

impl flui_foundation::inspect::Inspect for Moves {
    fn kind(&self) -> &'static str {
        "Moves"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for Moves {
    type Arity = Single;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Single, BoxParentData>,
    ) -> RenderResult<Size> {
        let child = ctx.layout_child(0, ctx.constraints().loosen())?;
        ctx.position_child(0, Offset::new(5.0, 5.0));
        Ok(ctx.constrain(Size::new(child.width + 10.0, child.height + 10.0)))
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Single>) {
        let own = Rect::from_origin_size(Point::ZERO, ctx.size());
        ctx.canvas().draw_rect(own, &Paint::fill(Color::RED));
        ctx.paint_child();
    }

    fn paint_effects(&self, _: Size) -> Option<PaintEffects> {
        let effects = match self.clip {
            Some(rect) => PaintEffects::NONE.with_clip(PaintClip::Rect {
                rect,
                behavior: Clip::HardEdge,
            }),
            None => PaintEffects::NONE,
        };
        if self.in_a_layer {
            let by = Matrix4::translation(self.by.dx, self.by.dy, 0.0);
            Some(effects.with_transform(PaintTransform::at_rest(by)))
        } else {
            Some(effects)
        }
    }

    fn own_move(&self, _: Size) -> Option<Offset> {
        (!self.in_a_layer).then_some(self.by)
    }
}

/// A 20 x 10 box that remembers the paint anchor it saw last.
#[derive(Clone, Debug, Default)]
pub(crate) struct Reads(pub(crate) Rc<Cell<Option<PaintAnchor>>>);

impl flui_foundation::inspect::Inspect for Reads {
    fn kind(&self) -> &'static str {
        "Reads"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for Reads {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> RenderResult<Size> {
        Ok(ctx.constrain(Size::new(20.0, 10.0)))
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Leaf>) {
        self.0.set(ctx.paint_anchor());
        let own = Rect::from_origin_size(Point::ZERO, ctx.size());
        ctx.canvas().draw_rect(own, &Paint::fill(Color::BLUE));
    }
}

/// `child` at (11, 13) of its parent.
fn inset(child: TreeNode) -> TreeNode {
    box_node(Mounted::new(RenderPadding::new(
        flui_foundation::geometry::EdgeInsets::new(13.0, 0.0, 0.0, 11.0),
    )))
    .child(child)
}

pub(crate) fn apart(child: TreeNode) -> TreeNode {
    box_node(Mounted::new(RenderRepaintBoundary)).child(child)
}

fn anchored(child: TreeNode) -> TreeNode {
    box_node(Mounted::new(RenderPaintAnchor)).child(child)
}

fn clipped(child: TreeNode) -> TreeNode {
    box_node(Mounted::new(RenderClipRect::new(Clip::HardEdge))).child(child)
}

pub(crate) fn run(tree: TreeNode) -> FrameRun {
    RenderTester::mount(tree)
        .with_constraints(BoxConstraints::loose(Size::new(200.0, 200.0)))
        .run_frame()
}

/// What the window shows of a frame, and the coordinates its nodes have.
#[derive(Debug, PartialEq)]
pub(crate) struct Shows {
    filled: Vec<(Rect, Color)>,
    clips: usize,
    /// The box of each node as it is drawn, and the part its clips leave.
    boxes: Vec<(Rect, Option<Rect>)>,
    leaf_at: (f64, f64),
    leaf_reads: Option<PaintAnchor>,
}

pub(crate) fn shows(run: &FrameRun, reads: &Reads) -> Shows {
    let draws = run.draw_list();
    let owner = run.owner();
    Shows {
        filled: draws.rects(),
        clips: draws.clips(),
        boxes: (owner.presented_nodes(TrackTime::REST).into_iter())
            .map(|node| (node.rect, node.visible))
            .collect(),
        leaf_at: owner
            .transform_to(run.id("leaf"), run.root())
            .expect("the leaf stands below the root")
            .transform_point(0.0, 0.0),
        leaf_reads: reads.0.get(),
    }
}

/// How a tree puts the node that moves, over its leaf, into its surroundings.
pub(crate) type Around = fn(TreeNode, TreeNode) -> TreeNode;

pub(crate) const AROUND: [(&str, Around); 10] = [
    ("alone", |moves, leaf| inset(moves.child(leaf))),
    ("under a boundary", |moves, leaf| {
        inset(apart(inset(moves.child(leaf))))
    }),
    ("inside a clip", |moves, leaf| {
        inset(clipped(inset(moves.child(leaf))))
    }),
    ("over a boundary", |moves, leaf| {
        inset(moves.child(inset(apart(inset(leaf)))))
    }),
    ("as a boundary's child, over a clip", |moves, leaf| {
        apart(moves.child(clipped(inset(leaf))))
    }),
    ("under an anchor", |moves, leaf| {
        inset(anchored(inset(moves.child(leaf))))
    }),
    ("under an anchor, over a boundary", |moves, leaf| {
        inset(anchored(inset(moves.child(inset(apart(leaf))))))
    }),
    ("under an anchor, between boundaries", |moves, leaf| {
        inset(anchored(apart(inset(moves.child(inset(apart(leaf)))))))
    }),
    ("over an anchor", |moves, leaf| {
        inset(moves.child(inset(anchored(inset(leaf)))))
    }),
    ("inside another move", |moves, leaf| {
        let outer = box_node(Moves::new(false)).label("outer");
        inset(anchored(outer.child(inset(moves.child(leaf)))))
    }),
];

/// The move is worth no layer, and nothing else tells it from one: in the picture, inside the
/// clips, in the boxes and coordinates, and in what a paint anchor above a node reads, that node
/// painted by the frame or alone.
///
/// Red-check: leave the move out of the origin, of the anchor, or of the space, which the anchor above
/// two boundaries is read through when the leaf is painted alone.
/// ```diff
/// src/pipeline/owner/paint.rs
/// -            inside.origin = self.origin + by;
/// ```
/// ```diff
/// src/pipeline/owner/paint.rs
/// -            inside.anchor = self.anchor.map(|frame| frame.moved(-by));
/// ```
/// ```diff
/// src/pipeline/owner/paint.rs
/// -            inside.space = self.space - by;
/// ```
#[test]
fn an_own_move_shows_what_a_transform_layer_does() {
    for (name, around) in AROUND {
        let [mut plain, mut layered] = [false, true].map(|in_a_layer| {
            let reads = Reads::default();
            let moves = box_node(Moves::new(in_a_layer)).label("moves");
            let leaf = box_node(reads.clone()).label("leaf");
            (run(around(moves, leaf)), reads)
        });
        let transforms = |run: &FrameRun| {
            let layers = run.structure();
            layers
                .iter()
                .filter(|kind| kind.contains("Transform"))
                .count()
        };
        assert_eq!(
            (transforms(&plain.0), transforms(&layered.0)),
            (0, 1),
            "{name}"
        );
        let first = shows(&plain.0, &plain.1);
        assert_eq!(first, shows(&layered.0, &layered.1), "{name}");
        for (run, _) in [&mut plain, &mut layered] {
            let leaf = run.id("leaf");
            run.mark_needs_paint(leaf);
            let _ = run.pump();
        }
        assert_eq!(first, shows(&plain.0, &plain.1), "{name}: painted alone");
        assert_eq!(
            first,
            shows(&layered.0, &layered.1),
            "{name}: painted alone"
        );
    }
}

/// A clip of the node's own effects lies where the node does, and the move is inside it, as a
/// transform is.
///
/// Red-check: build the own effects at the moved origin.
/// ```diff
/// src/pipeline/owner/paint/node.rs
///                  let size = render_node.laid_out_size();
/// -                own_effect_layers(effects, site.origin, size, own_effects);
/// +                own_effect_layers(effects, inside.origin, size, own_effects);
/// ```
#[test]
fn an_own_move_is_inside_the_nodes_own_clip() {
    let clip_of = |in_a_layer| {
        let mut moves = Moves::new(in_a_layer);
        moves.clip = Some(Rect::from_ltwh(0.0, 0.0, 30.0, 20.0));
        let tree = inset(box_node(moves).child(box_node(Reads::default()).label("leaf")));
        let run = run(tree);
        let snapshot = run.snapshot();
        snapshot
            .lines()
            .find(|line| line.contains("Clip"))
            .map_or_else(
                || panic!("no clip layer in {snapshot}"),
                |line| line.trim().to_owned(),
            )
    };
    assert_eq!(clip_of(false), clip_of(true));
}

/// A move that changes paints the node again and what stands in it, and nothing of the children
/// that are painted apart.
#[test]
fn a_changed_own_move_takes_a_paint() {
    let reads = Reads::default();
    let tree = inset(
        box_node(Moves::new(false))
            .label("moves")
            .child(apart(box_node(reads.clone()).label("leaf"))),
    );
    let mut run = run(tree);
    let moves = run.id("moves");
    reads.0.set(Some(PaintAnchor {
        offset: BY,
        size: Size::ZERO,
    }));
    run.advance_paint::<Moves>(moves, |moves| moves.by = Offset::new(60.0, 0.0));
    let filled = run.draw_list().rects();
    assert_eq!(filled[0].0.origin(), Point::new(11.0 + 60.0, 13.0));
    assert_eq!(filled[1].0.origin(), Point::new(16.0 + 60.0, 18.0));
    assert!(reads.0.get().is_some(), "the leaf is not painted again");
}

/// A move that is not finite is none: the node, its child and their places stay where it lies.
#[test]
fn a_move_that_is_not_finite_is_none() {
    let shown = |by| {
        let reads = Reads::default();
        let mut moves = Moves::new(false);
        moves.by = by;
        let leaf = box_node(reads.clone()).label("leaf");
        let run = run(inset(anchored(box_node(moves).child(leaf))));
        shows(&run, &reads)
    };
    let still = shown(Offset::ZERO);
    for by in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(shown(Offset::new(by, 0.0)), still, "{by} along x");
        assert_eq!(shown(Offset::new(0.0, by)), still, "{by} along y");
    }
}
