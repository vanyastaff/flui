//! A layout begins at the render object that changed and ends at the first one whose size stays
//! (ADR-0643). What is laid out and where everything stands is what a fresh owner of the same tree
//! has, whatever a parent took from a child: its size, its line, an intrinsic answer, or the size it
//! had under other constraints first.

use std::fmt::Write as _;

use flui_foundation::geometry::{Offset, Rect, Size};
use flui_foundation::testing::goals::Goals;
use flui_foundation::{RenderId, Variable};
use flui_painting::paint::{Clip, Paint};
use flui_painting::styling::Color;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::context::{
    BoxHitTestContext, BoxIntrinsicsContext, BoxLayoutContext, PaintContext,
};
use flui_rendering::parent_data::BoxParentData;
use flui_rendering::pipeline::PipelineOwner;
use flui_rendering::storage::IntrinsicDimension;
use flui_rendering::testing::{
    DrawList, SceneHost, TreeNode, box_node, tree, update_render_object,
};
use flui_rendering::traits::{RenderBox, TextBaseline};
use flui_rendering::{RenderError, RenderUpdateImpact};

use crate::nested_boundary_capture::Lcg;
use crate::subscriber_panics::PanicsOnEventWith;

/// How a [`Block`] lays its children out, which says what of them it rests on.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Lays {
    /// One under another, each as large as it asks, and as large as they are together.
    Stacked,
    /// As `Stacked`, and of one size whatever they are.
    Windowed,
    /// The first twice: as it asks, which is the width of the block, and then in a room of 10.
    Twice,
    /// The first so that its line is at 30, in a block of one size.
    OnLine,
    /// The first in the width it says it needs, in a block of one size.
    Asking,
    /// Each tight, so that each ends the mark of a change in it.
    Tight,
    /// As `Twice`, the second time in a fixed room. Not among `LAYS`: a block that is a boundary in
    /// that room alone ends a mark too low two levels down (`docs/gaps.md`).
    Pressed,
    /// The first in the room of the block itself.
    Through,
    /// Not at all: it breaks the contract. Not among `LAYS`.
    Fails,
    /// The first alone, the others in no room.
    First,
}

const LAYS: [Lays; 8] = [
    Lays::Stacked,
    Lays::Windowed,
    Lays::Twice,
    Lays::OnLine,
    Lays::Asking,
    Lays::Tight,
    Lays::Through,
    Lays::First,
];

/// A box of the tree: a rect of its own size, over which its children stand. One without children is
/// as large as `own`, in the room it is given.
#[derive(Debug, Clone, Copy)]
struct Block {
    lays: Lays,
    own: Size,
    line: f64,
}

impl flui_foundation::inspect::Inspect for Block {
    fn kind(&self) -> &'static str {
        "Block"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for Block {
    type Arity = Variable;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        if self.lays == Lays::Fails {
            return Err(RenderError::contract_violation("Block", "fails"));
        }
        let constraints = *ctx.constraints();
        let loose = BoxConstraints::loose(Size::new(90.0, 90.0));
        let count = ctx.child_count();
        if count == 0 {
            return Ok(constraints.constrain(self.own));
        }
        // A child nobody lays out stands as the last layout left it, or is shown if none did.
        for index in 0..count {
            ctx.position_child(index, Offset::ZERO);
            if index > 0 && !matches!(self.lays, Lays::Stacked | Lays::Windowed | Lays::Tight) {
                ctx.layout_child(index, BoxConstraints::tight(Size::ZERO))?;
            }
        }
        let size = match self.lays {
            Lays::Stacked | Lays::Windowed | Lays::Tight => {
                let given = if self.lays == Lays::Tight {
                    BoxConstraints::tight(Size::new(20.0, 20.0))
                } else {
                    loose
                };
                let mut size = Size::new(0.0, self.own.height);
                for index in 0..count {
                    let child = ctx.layout_child(index, given)?;
                    ctx.position_child(index, Offset::new(0.0, size.height));
                    size = Size::new(size.width.max(child.width), size.height + child.height);
                }
                if self.lays == Lays::Windowed {
                    Size::new(60.0, 40.0)
                } else {
                    size
                }
            }
            Lays::Twice => {
                let asked = ctx.layout_child(0, loose)?;
                ctx.layout_child(0, BoxConstraints::loose(Size::new(10.0, 10.0)))?;
                asked
            }
            Lays::Pressed => {
                let asked = ctx.layout_child(0, loose)?;
                ctx.layout_child(0, BoxConstraints::tight(Size::new(10.0, 10.0)))?;
                asked
            }
            Lays::OnLine => {
                ctx.layout_child(0, loose)?;
                let line = ctx
                    .child_distance_to_actual_baseline(0, TextBaseline::Alphabetic)?
                    .unwrap_or(0.0);
                ctx.position_child(0, Offset::new(0.0, 30.0 - line));
                Size::new(60.0, 40.0)
            }
            Lays::Asking => {
                let width = ctx.child_max_intrinsic_width(0, 90.0)?;
                ctx.layout_child(0, BoxConstraints::tight(Size::new(width, 10.0)))?;
                Size::new(60.0, 40.0)
            }
            Lays::Through | Lays::Fails => ctx.layout_child(0, constraints)?,
            Lays::First => ctx.layout_child(0, loose)?,
        };
        Ok(constraints.constrain(size))
    }

    fn compute_max_intrinsic_width(
        &self,
        height: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        if ctx.child_count() == 0 {
            Ok(self.own.width)
        } else {
            ctx.child_max_intrinsic_width(0, height)
        }
    }

    fn forwards_baseline_to_only_child(&self, _: TextBaseline) -> bool {
        self.lays == Lays::Stacked
    }

    fn compute_distance_to_actual_baseline(
        &self,
        _: TextBaseline,
    ) -> flui_rendering::RenderResult<Option<f64>> {
        Ok((self.lays != Lays::Stacked).then_some(self.line))
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Variable>) {
        let size = ctx.size();
        let drawn = Rect::from_ltrb(0.0, 0.0, size.width, size.height);
        ctx.canvas()
            .draw_rect(drawn, &Paint::fill(Color::rgb(0, 0, 255)));
        if self.lays == Lays::Windowed {
            // What is outside is measured and not painted (ADR-0490).
            ctx.with_clip_rect(drawn, Clip::HardEdge, PaintContext::paint_children_in_order);
        } else {
            ctx.paint_children_in_order();
        }
    }

    fn hit_test(&self, _ctx: &mut BoxHitTestContext<'_, Variable, BoxParentData>) -> bool {
        false
    }
}

#[derive(Debug)]
struct Item {
    block: Block,
    children: Vec<usize>,
    live: Option<RenderId>,
}

/// A tree, as a list of its blocks and as an owner holds it.
struct BlockTree {
    rng: Lcg,
    items: Vec<Item>,
    labels: Vec<&'static str>,
    owner: PipelineOwner,
    scene: SceneHost,
    log: String,
}

/// What an owner has of a tree: each block with its size and place, then what the scene shows.
type Stands = (Vec<(usize, Size, Offset)>, Vec<Rect<f64>>);

impl BlockTree {
    fn random(seed: u64, labels: Vec<&'static str>) -> Self {
        let mut block_tree = Self {
            rng: Lcg(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15)),
            items: Vec::new(),
            labels,
            owner: owner(),
            scene: SceneHost::new(),
            log: String::new(),
        };
        block_tree.grow(5);
        block_tree.mount();
        block_tree
    }

    fn mount(&mut self) {
        let spec = self.spec(0);
        let (root, ids) = tree::mount(&mut self.owner, spec);
        for (item, label) in self.items.iter_mut().zip(&self.labels) {
            item.live = ids.get(label);
        }
        self.owner.set_root_id(Some(root));
    }

    fn block(&mut self) -> Block {
        Block {
            lays: LAYS[self.rng.next(LAYS.len())],
            own: Size::new(
                [5.0, 12.0, 25.0][self.rng.next(3)],
                [5.0, 12.0, 25.0][self.rng.next(3)],
            ),
            line: [3.0, 7.0][self.rng.next(2)],
        }
    }

    fn grow(&mut self, depth: usize) -> usize {
        let at = self.items.len();
        let block = self.block();
        self.items.push(Item {
            block,
            children: Vec::new(),
            live: None,
        });
        if depth > 0 {
            for _ in 0..self.rng.next(4) {
                let child = self.grow(depth - 1);
                self.items[at].children.push(child);
            }
        }
        at
    }

    fn spec(&self, item: usize) -> TreeNode {
        let mut node = box_node(self.items[item].block).label(self.labels[item]);
        for &child in &self.items[item].children {
            node = node.child(self.spec(child));
        }
        node
    }

    fn live(&self, item: usize) -> RenderId {
        self.items[item].live.expect("it is mounted")
    }

    /// Gives a block other measures, or its children in another order.
    fn edit(&mut self) {
        let item = self.rng.next(self.items.len());
        if self.rng.next(8) == 0 && self.items[item].children.len() > 1 {
            self.items[item].children.reverse();
            let children: Vec<RenderId> = (self.items[item].children.iter())
                .map(|&child| self.live(child))
                .collect();
            let _ = self.owner.set_render_children(self.live(item), &children);
            let _ = write!(self.log, " turn {item} over;");
            return;
        }
        let mut block = self.block();
        if self.rng.next(6) > 0 {
            block.lays = self.items[item].block.lays;
        }
        self.items[item].block = block;
        let live = self.live(item);
        update_render_object::<Block>(&mut self.owner, live, |held| {
            *held = block;
            RenderUpdateImpact::LAYOUT
        });
        let _ = write!(self.log, " {item} is {block:?};");
    }

    /// Runs the frames the owner owes.
    fn settle(&mut self) {
        for _ in 0..4 {
            let _ = (self.scene.run_frame(&mut self.owner)).expect("a frame");
            if !self.owner.has_dirty_nodes() {
                return;
            }
        }
        panic!("every frame owes another");
    }

    fn stands(&self) -> Stands {
        let mut placed = Vec::new();
        self.read(0, &mut placed);
        let drawn = DrawList::of_scene(Some(self.scene.version()), |_| true).rects();
        (placed, drawn.into_iter().map(|(rect, _)| rect).collect())
    }

    fn read(&self, item: usize, placed: &mut Vec<(usize, Size, Offset)>) {
        let node = self.owner.render_tree().get(self.live(item)).expect("live");
        assert!(!node.needs_layout(), "{item} still asks for a layout");
        placed.push((item, node.geometry_box().expect("laid out"), node.offset()));
        let Item {
            block, children, ..
        } = &self.items[item];
        let shown = match block.lays {
            Lays::Stacked | Lays::Windowed | Lays::Tight => children.len(),
            Lays::Twice
            | Lays::Pressed
            | Lays::Fails
            | Lays::OnLine
            | Lays::Asking
            | Lays::Through
            | Lays::First => children.len().min(1),
        };
        for &child in &children[..shown] {
            self.read(child, placed);
        }
    }

    /// What a fresh owner has of the same tree.
    fn afresh(&self) -> Stands {
        let mut fresh = Self {
            rng: Lcg(0),
            items: (self.items.iter())
                .map(|item| Item {
                    block: item.block,
                    children: item.children.clone(),
                    live: None,
                })
                .collect(),
            labels: self.labels.clone(),
            owner: owner(),
            scene: SceneHost::new(),
            log: String::new(),
        };
        fresh.mount();
        fresh.settle();
        fresh.stands()
    }
}

fn owner() -> PipelineOwner {
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(100.0, 100.0))));
    owner
}

fn labels(count: usize) -> Vec<&'static str> {
    (0..count)
        .map(|item| &*Box::leak(format!("block {item}").into_boxed_str()))
        .collect()
}

#[test]
fn every_block_stands_where_a_whole_layout_puts_it_after_random_edits() {
    let labels = labels(400);
    let goals = Goals::new();
    let ended_below = goals.must_times(200, "a layout ended below the root");
    for seed in 0..600 {
        let mut block_tree = BlockTree::random(seed, labels.clone());
        for _ in 0..10 {
            let before = block_tree.owner.counters();
            block_tree.settle();
            let laid_out = block_tree.owner.counters().since(before).nodes_laid_out;
            ended_below.reach_if(laid_out > 0 && laid_out < block_tree.items.len() as u64 / 4);
            assert_eq!(
                block_tree.stands(),
                block_tree.afresh(),
                "seed {seed}, after{}: {:#?}",
                block_tree.log,
                block_tree.items
            );
            for _ in 0..=block_tree.rng.next(3) {
                block_tree.edit();
            }
            block_tree.log.push_str(" frame;");
        }
    }
}

/// Mounts `blocks`, each with its parent, and runs the first frames.
fn mounted(blocks: &[(Lays, Option<usize>)]) -> BlockTree {
    let mut block_tree = BlockTree {
        rng: Lcg(1),
        items: Vec::new(),
        labels: labels(blocks.len()),
        owner: owner(),
        scene: SceneHost::new(),
        log: String::new(),
    };
    for (item, &(lays, parent)) in blocks.iter().enumerate() {
        block_tree.items.push(Item {
            block: Block {
                lays,
                own: Size::new(20.0, 20.0),
                line: 5.0,
            },
            children: Vec::new(),
            live: None,
        });
        if let Some(parent) = parent {
            block_tree.items[parent].children.push(item);
        }
    }
    block_tree.mount();
    block_tree.settle();
    block_tree
}

/// Gives `item` a size and a line of its own, runs a frame, and answers how many blocks it laid out
/// and painted.
fn resized(block_tree: &mut BlockTree, items: &[usize], own: Size, line: f64) -> (u64, u64) {
    for &item in items {
        (
            block_tree.items[item].block.own,
            block_tree.items[item].block.line,
        ) = (own, line);
        let (block, live) = (block_tree.items[item].block, block_tree.live(item));
        update_render_object::<Block>(&mut block_tree.owner, live, |held| {
            *held = block;
            RenderUpdateImpact::LAYOUT
        });
    }
    let before = block_tree.owner.counters();
    block_tree.settle();
    let done = block_tree.owner.counters().since(before);
    assert_eq!(block_tree.stands(), block_tree.afresh());
    (done.nodes_laid_out, done.nodes_painted)
}

const SAME: Size = Size::new(20.0, 20.0);

#[test]
fn a_layout_ends_at_the_first_block_whose_size_stays() {
    use Lays::{Stacked, Windowed};
    // A window of two stacks of two in a stack at the root.
    let tree = [
        (Stacked, None),
        (Windowed, Some(0)),
        (Stacked, Some(1)),
        (Stacked, Some(2)),
        (Stacked, Some(2)),
        (Stacked, Some(1)),
    ];
    let mut block_tree = mounted(&tree);
    assert_eq!(
        resized(&mut block_tree, &[3], SAME, 5.0),
        (1, 1),
        "its own size"
    );
    let (laid_out, _) = resized(&mut block_tree, &[3], Size::new(20.0, 12.0), 5.0);
    assert_eq!(laid_out, 3, "the leaf, the stack it is in and the window");
}

#[test]
fn a_parent_that_read_more_than_a_size_is_laid_out_with_its_child() {
    use Lays::{Asking, OnLine, Stacked, Through, Twice};
    let through_a_stack = |reader| {
        [
            (Stacked, None),
            (reader, Some(0)),
            (Stacked, Some(1)),
            (Stacked, Some(2)),
        ]
    };
    let mut block_tree = mounted(&through_a_stack(OnLine));
    assert_eq!(
        resized(&mut block_tree, &[3], SAME, 9.0).0,
        3,
        "its line moved"
    );
    let mut block_tree = mounted(&through_a_stack(Twice));
    assert_eq!(
        resized(&mut block_tree, &[3], Size::new(30.0, 20.0), 5.0).0,
        // The block that asks twice, over which the climb begins, the stack in each of its rooms, the leaf,
        // and the root over the block, which is as wide as the first answer.
        5,
    );
    let mut block_tree = mounted(&through_a_stack(Asking));
    resized(&mut block_tree, &[3], Size::new(30.0, 20.0), 5.0);
    // What changed is below the one sized twice, and keeps its size in the last of the two rooms.
    let mut block_tree = mounted(&[
        (Stacked, None),
        (Twice, Some(0)),
        (Through, Some(1)),
        (Stacked, Some(2)),
    ]);
    resized(&mut block_tree, &[3], Size::new(30.0, 20.0), 5.0);
}

#[test]
fn a_frame_of_many_changes_is_laid_out_from_its_boundary() {
    let tree: Vec<_> = (0..20)
        .map(|item| (Lays::Stacked, (item > 0).then_some(0)))
        .collect();
    let mut block_tree = mounted(&tree);
    let leaves: Vec<usize> = (1..20).collect();
    assert_eq!(resized(&mut block_tree, &leaves[..16], SAME, 5.0).0, 16);
    assert_eq!(
        resized(&mut block_tree, &leaves[..17], SAME, 5.0).0,
        18,
        "and the root"
    );
}

/// A change that moves each block over it is laid out from the boundary after the 32 that found no
/// end, and stands the same.
#[test]
fn a_change_that_reaches_far_is_laid_out_from_its_boundary() {
    let chain: Vec<_> = (0..50)
        .map(|item: usize| (Lays::Stacked, item.checked_sub(1)))
        .collect();
    let mut block_tree = mounted(&chain);
    let (laid_out, _) = resized(&mut block_tree, &[49], Size::new(25.0, 25.0), 5.0);
    assert_eq!(laid_out, 50, "no block twice");
}

#[test]
fn a_block_fixed_in_the_second_of_two_rooms_has_its_change_told() {
    let mut block_tree = mounted(&[
        (Lays::Stacked, None),
        (Lays::Pressed, Some(0)),
        (Lays::Stacked, Some(1)),
    ]);
    resized(&mut block_tree, &[2], Size::new(30.0, 20.0), 5.0);
}

/// A question from outside between two marks sends the second past the boundary the first ended at.
/// What lies between that boundary and the next waits for a layout, and gets it.
#[test]
fn a_question_between_two_marks_leaves_no_block_waiting() {
    let mut block_tree = mounted(&[
        (Lays::Stacked, None),
        (Lays::Tight, Some(0)),
        (Lays::Stacked, Some(1)),
        (Lays::Stacked, Some(2)),
        (Lays::Stacked, Some(2)),
        (Lays::Stacked, Some(0)),
    ]);
    let (first, second, beside) = (block_tree.live(3), block_tree.live(4), block_tree.live(5));
    block_tree.owner.mark_needs_layout(first);
    (block_tree.owner)
        .box_intrinsic_dimension(block_tree.live(2), IntrinsicDimension::MaxWidth, 90.0)
        .expect("a width");
    block_tree.owner.mark_needs_layout(second);
    block_tree.owner.mark_needs_layout(beside);
    block_tree.settle();
    assert_eq!(block_tree.stands(), block_tree.afresh());
}

/// A block below the change breaks its contract, and the subscriber panics at the report of it. The
/// panic goes on, as it does from a layout that begins at a boundary.
#[test]
fn a_subscriber_that_panics_at_a_failure_below_a_change_is_heard() {
    let mut kept = mounted(&[
        (Lays::Stacked, None),
        (Lays::Windowed, Some(0)),
        (Lays::Stacked, Some(1)),
    ]);
    kept.items[2].block.lays = Lays::Fails;
    for item in [1, 2] {
        let (block, live) = (kept.items[item].block, kept.live(item));
        update_render_object::<Block>(&mut kept.owner, live, |held| {
            *held = block;
            RenderUpdateImpact::LAYOUT
        });
    }
    // A second dispatcher keeps the callsites' interest from being cached against another thread's
    // empty default.
    let _second = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
    let heard = tracing::subscriber::with_default(PanicsOnEventWith("failed"), || {
        tracing::callsite::rebuild_interest_cache();
        flui_foundation::panic::catch(|| kept.owner.layout_pass().run_layout())
    });
    tracing::callsite::rebuild_interest_cache();
    assert!(heard.is_err(), "the subscriber's panic goes on");
    assert!(!kept.owner.is_laying_out(), "the layout phase was left");
}
