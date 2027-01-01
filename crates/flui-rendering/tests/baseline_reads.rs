//! A parent that reads a child's baseline in its layout depends on that baseline as it depends
//! on the child's size: a child that moves its baseline at an unchanged size lays its reader out
//! again, a relayout boundary between them included (ADR-0433).

use flui_foundation::geometry::{Offset, Size};
use flui_foundation::{Leaf, RenderId, Single};
use flui_objects::{RenderConstrainedBox, RenderFlex};
use flui_rendering::layout::Mounted;
use flui_rendering::{
    constraints::BoxConstraints,
    context::{BoxHitTestContext, BoxLayoutContext},
    parent_data::BoxParentData,
    storage::RenderNode,
    testing::{FrameRun, Probe, RenderTester, TreeNode, append_child, box_node},
    traits::{RenderBox, TextBaseline},
};

/// The side of the child and of the box that holds it.
const SIDE: f64 = 40.0;

/// Where the aligner puts its child's baseline, from its own top.
const LINE: f64 = 50.0;

/// A box that places its only child, laid out at `SIDE`, tight or loose, so that the child's
/// baseline of the kind it reads lies at `LINE`.
#[derive(Debug)]
struct BaselineAligner {
    /// Whether the child is laid out tight, which makes it a relayout boundary.
    tight: bool,
    /// The kind of baseline it reads.
    kind: TextBaseline,
    /// Whether it reads the baseline at all; one that does not places its child at the top.
    reads: bool,
}

impl flui_foundation::inspect::Inspect for BaselineAligner {
    fn kind(&self) -> &'static str {
        "BaselineAligner"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for BaselineAligner {
    type Arity = Single;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Single, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        let side = Size::new(SIDE, SIDE);
        let child = if self.tight {
            BoxConstraints::tight(side)
        } else {
            BoxConstraints::loose(side)
        };
        ctx.layout_child(0, child)?;
        let baseline = if self.reads {
            ctx.child_distance_to_actual_baseline(0, self.kind)?
                .unwrap_or(SIDE)
        } else {
            LINE
        };
        ctx.position_child(0, Offset::new(0.0, LINE - baseline));
        Ok(ctx.constraints().constrain(Size::new(SIDE, LINE + SIDE)))
    }

    fn hit_test(&self, _ctx: &mut BoxHitTestContext<'_, Single, BoxParentData>) -> bool {
        false
    }
}

/// A leaf that fills its constraints and reports a baseline of one kind at `baseline`, and none
/// of the other kind.
#[derive(Debug)]
struct MovableBaseline {
    baseline: f64,
    kind: TextBaseline,
}

impl flui_foundation::inspect::Inspect for MovableBaseline {
    fn kind(&self) -> &'static str {
        "MovableBaseline"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for MovableBaseline {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok(ctx.constraints().biggest())
    }

    fn hit_test(&self, _ctx: &mut BoxHitTestContext<'_, Leaf, BoxParentData>) -> bool {
        false
    }

    fn compute_distance_to_actual_baseline(
        &self,
        baseline: TextBaseline,
    ) -> flui_rendering::RenderResult<Option<f64>> {
        Ok((baseline == self.kind).then_some(self.baseline))
    }
}

fn node(run: &FrameRun, id: RenderId) -> &RenderNode {
    run.owner()
        .render_tree()
        .get(id)
        .expect("render id must be live")
}

/// The aligner reads the leaf's baseline directly, through a `RenderConstrainedBox` it lays out
/// tight, and through one it lays out loose, which forwards the leaf's baseline as its own and
/// lays the leaf out tight. The leaf is a relayout boundary in each tree, and so is the
/// forwarding box laid out tight, so a mark of the leaf stops below the aligner unless the read
/// recorded it. The leaf moves its baseline at the same size: the aligner lays out again and
/// puts the new baseline on its line. An aligner that reads the ideographic baseline of a leaf
/// that has no alphabetic one is left alone when that line holds, so a read is compared by its
/// kind.
#[test]
pub(crate) fn a_baseline_moved_below_a_relayout_boundary_moves_its_reader() {
    for case in [
        "direct",
        "forwarded",
        "forwarded loosely",
        "direct ideographic",
    ] {
        let forwarded = case.starts_with("forwarded");
        let tight = case != "forwarded loosely";
        let kind = if case == "direct ideographic" {
            TextBaseline::Ideographic
        } else {
            TextBaseline::Alphabetic
        };
        let leaf = box_node(MovableBaseline {
            baseline: 30.0,
            kind,
        })
        .label("leaf");
        let child = if forwarded {
            box_node(Mounted::new(RenderConstrainedBox::new(
                BoxConstraints::tight(Size::new(SIDE, SIDE)),
            )))
            .label("proxy")
            .child(leaf)
        } else {
            leaf
        };
        let mut run = RenderTester::mount(
            box_node(BaselineAligner {
                tight,
                kind,
                reads: true,
            })
            .label("aligner")
            .child(child),
        )
        .with_constraints(BoxConstraints::loose(Size::new(200.0, 200.0)))
        .run_frame();
        let (aligner, leaf) = (run.id("aligner"), run.id("leaf"));
        let placed = run.owner().render_tree().children(aligner)[0];
        assert!(
            node(&run, leaf).is_relayout_boundary(),
            "the leaf is a relayout boundary ({case})"
        );
        assert_eq!(
            node(&run, placed).is_relayout_boundary(),
            tight,
            "the aligner's child is a relayout boundary when laid out tight ({case})"
        );
        assert_eq!(
            node(&run, placed).offset(),
            Offset::new(0.0, LINE - 30.0),
            "the first frame puts the baseline on the line ({case})"
        );

        let before = run.owner().counters();
        run.update::<MovableBaseline>(leaf, |leaf| leaf.baseline = 12.0);
        run.pump();
        assert_eq!(
            node(&run, leaf).offset(),
            if forwarded {
                Offset::ZERO
            } else {
                Offset::new(0.0, LINE - 12.0)
            },
            "the leaf keeps its place in the forwarding box ({case})"
        );
        assert_eq!(
            node(&run, placed).offset(),
            Offset::new(0.0, LINE - 12.0),
            "the aligner puts the moved baseline on its line ({case})"
        );
        assert_eq!(
            run.owner().counters().since(before).nodes_laid_out,
            2,
            "the leaf and the aligner laid out, and nothing between them ({case})"
        );

        // The aligner's relayout read the baseline again and recorded what it saw, so a
        // second move reaches it as the first did.
        let before = run.owner().counters();
        run.update::<MovableBaseline>(leaf, |leaf| leaf.baseline = 20.0);
        run.pump();
        assert_eq!(
            node(&run, placed).offset(),
            Offset::new(0.0, LINE - 20.0),
            "the aligner read the baseline again after its relayout ({case})"
        );
        assert_eq!(
            run.owner().counters().since(before).nodes_laid_out,
            2,
            "the second move laid out the leaf and the aligner ({case})"
        );

        // A relayout of the leaf that leaves its line where the aligner read it lays out the
        // leaf alone.
        let before = run.owner().counters();
        run.update::<MovableBaseline>(leaf, |leaf| leaf.baseline = 20.0);
        run.pump();
        assert_eq!(
            node(&run, placed).offset(),
            Offset::new(0.0, LINE - 20.0),
            "the line held ({case})"
        );
        assert_eq!(
            run.owner().counters().since(before).nodes_laid_out,
            1,
            "a line that held leaves the aligner alone ({case})"
        );

        // An aligner that stops reading keeps the record of its last read, which can lay it out
        // once more; that layout takes the record, so a later move leaves it alone.
        run.update::<BaselineAligner>(aligner, |aligner| aligner.reads = false);
        run.pump();
        run.update::<MovableBaseline>(leaf, |leaf| leaf.baseline = 25.0);
        run.pump();
        let before = run.owner().counters();
        run.update::<MovableBaseline>(leaf, |leaf| leaf.baseline = 30.0);
        run.pump();
        assert_eq!(
            run.owner().counters().since(before).nodes_laid_out,
            1,
            "a move after the record was taken lays out the leaf alone ({case})"
        );
    }
}

/// A leaf the reader aligns, below a box that takes the same constraints wherever `label` is
/// put: a layout of `label` serves that box, and neither the reader nor the leaf is entered.
fn aligned_leaf(label: &'static str, leaf: &'static str) -> TreeNode {
    let tight = || {
        box_node(Mounted::new(RenderConstrainedBox::new(
            BoxConstraints::tight(Size::new(SIDE, LINE + SIDE)),
        )))
    };
    tight().label(label).child(
        tight().child(
            box_node(BaselineAligner {
                tight: true,
                kind: TextBaseline::Alphabetic,
                reads: true,
            })
            .child(
                box_node(MovableBaseline {
                    baseline: 30.0,
                    kind: TextBaseline::Alphabetic,
                })
                .label(leaf),
            ),
        ),
    )
}

/// A subtree attached under another parent keeps the marks and the baseline reads inside it: a
/// leaf whose line moved before, during or after the move lays its reader out again, also where
/// the subtree was split off a batch, and in what stays of that batch.
#[test]
fn a_moved_subtree_keeps_its_marks_and_the_baselines_read_inside_it() {
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Marked {
        Before,
        WhileDetached,
        After,
    }
    for marked in [Marked::Before, Marked::WhileDetached, Marked::After] {
        for split in [false, true] {
            let row = |label| box_node(Mounted::new(RenderFlex::row())).label(label);
            let mut run = RenderTester::mount(
                row("root")
                    .child(
                        row("batch")
                            .child(aligned_leaf("moved", "moved leaf"))
                            .child(aligned_leaf("stays", "stays leaf")),
                    )
                    .child(row("to")),
            )
            .with_constraints(BoxConstraints::loose(Size::new(200.0, 200.0)))
            .run_frame();
            let (root, batch, moved, to) = (
                run.id("root"),
                run.id("batch"),
                run.id("moved"),
                run.id("to"),
            );
            let leaves = [run.id("moved leaf"), run.id("stays leaf")];
            let move_lines = |run: &mut FrameRun| {
                for leaf in leaves {
                    run.update::<MovableBaseline>(leaf, |leaf| leaf.baseline = 12.0);
                }
            };

            if marked == Marked::Before {
                move_lines(&mut run);
            }
            let owner = run.owner_mut();
            let parts = if split {
                let mut rest = owner
                    .detach_render_subtrees(&[batch])
                    .expect("attached subtree");
                let part = owner
                    .split_detached_render_subtrees(&mut rest, &[moved])
                    .expect("the batch holds it");
                vec![(root, batch, rest), (to, moved, part)]
            } else {
                let part = owner
                    .detach_render_subtrees(&[moved])
                    .expect("attached subtree");
                vec![(to, moved, part)]
            };
            if marked == Marked::WhileDetached {
                move_lines(&mut run);
            }
            let before = run.owner().counters();
            for (parent, child, token) in parts {
                append_child(run.owner_mut(), parent, child);
                run.owner_mut()
                    .attach_render_subtrees(token)
                    .expect("the same subtree under a live parent");
            }
            run.pump();
            if marked == Marked::After {
                assert_eq!(
                    run.owner().counters().since(before).nodes_laid_out,
                    4,
                    "the three rows and the moved box laid out, nothing in it (split: {split})"
                );
                let before = run.owner().counters();
                move_lines(&mut run);
                run.pump();
                assert_eq!(
                    run.owner().counters().since(before).nodes_laid_out,
                    4,
                    "each leaf and its reader laid out (split: {split})"
                );
            }
            for leaf in leaves {
                assert_eq!(
                    node(&run, leaf).offset(),
                    Offset::new(0.0, LINE - 12.0),
                    "the reader puts the moved line on its own (marked {marked:?}, split: {split})"
                );
            }
        }
    }
}
