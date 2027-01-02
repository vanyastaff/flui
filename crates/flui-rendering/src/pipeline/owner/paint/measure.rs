//! Learning how far a subtree reaches without painting it (ADR-0490).
//!
//! A child laid out where the clips open around it hide its box most likely shows nothing.
//! [`PipelineOwner::look`] runs the paint of its subtree into a canvas that only measures:
//! every node is reached and records its fragment as it does in a paint, and what the
//! fragments hold is read for its extent and dropped. No glyph is collected, and nothing
//! enters the content.

use flui_foundation::{RenderId, ensure_stack};
use smallvec::SmallVec;

use super::super::PipelineOwner;
use super::child_order::PaintedChildren;
use super::composer::FragmentComposer;
use super::node::{NodeStep, RecordedFor, RecordedFragment};
use super::reach::{Cull, FragmentReach, Reach, ScopeReach, WalkReport};
use super::{PaintInputs, PaintSite, Standing, painted_box};
use crate::context::FragmentOp;
use crate::storage::RenderNode;

/// What is known of a child before it is painted, under the clips open around it.
#[derive(Clone, Copy, Debug)]
pub(super) enum Look {
    /// The clips hide all of it: this is what a walk of it learned.
    Hidden(WalkReport),
    /// It may show.
    MayShow,
    /// It may show, and what was learned of it spent the paint flags of the nodes below it.
    MayShowSpent,
}

impl PipelineOwner {
    /// Whether the clips at `site` hide all of `child_id`: read from the reach kept of it
    /// while it owes no paint, measured when its box lies outside them, and not asked
    /// when its box may show.
    ///
    /// A child of which the last walk found that only a paint tells how far it reaches is
    /// painted: what stops a measure, such as a repaint boundary or a read of the anchor below the
    /// child, is found again by the paint, which says when it is gone.
    pub(super) fn look(
        &self,
        composer: &mut FragmentComposer<'_, '_, '_>,
        child_id: RenderId,
        child: &RenderNode,
        site: PaintSite,
        inputs: &PaintInputs<'_>,
    ) -> Look {
        let PaintSite { origin, cull, .. } = site;
        let owes = child.owes_paint_work();
        if let Some(kept) = composer.work.reach.kept(child_id, owes, origin, cull) {
            return if kept.reach.hidden_by(cull) {
                Look::Hidden(kept)
            } else {
                Look::MayShow
            };
        }
        let outside = painted_box(child)
            .map_or(Reach::Nothing, |own| {
                Reach::Within(own.translate_offset(origin))
            })
            .hidden_by(cull);
        if !outside || composer.work.reach.is_paint_only(child_id) {
            return Look::MayShow;
        }
        let measured = self.measure_subtree(composer, child_id, site, inputs);
        let measured = composer.work.reach.keep(child_id, origin, measured);
        if measured.reach.hidden_by(cull) {
            Look::Hidden(measured)
        } else {
            Look::MayShowSpent
        }
    }

    /// What a paint of `node_id` at `site` would learn, [`Reach::Pinned`] where only a paint
    /// can tell: the subtree holds a repaint boundary, a node whose paint panics, now or the
    /// last time, or reads back what it drew, or anything else that is painted whatever the
    /// clips are.
    ///
    /// The box may be wider than the ink of a paint, never narrower
    /// ([`MeasuringCanvas`](flui_painting::MeasuringCanvas)). Every node it reaches, but for one
    /// whose last paint panicked, is taken as painted: its flags are cleared, its consumed layer
    /// updates, its text loans and the order of its children are recorded.
    fn measure_subtree(
        &self,
        composer: &mut FragmentComposer<'_, '_, '_>,
        node_id: RenderId,
        site: PaintSite,
        inputs: &PaintInputs<'_>,
    ) -> WalkReport {
        ensure_stack(|| self.measure_subtree_impl(composer, node_id, site, inputs))
    }

    fn measure_subtree_impl(
        &self,
        composer: &mut FragmentComposer<'_, '_, '_>,
        node_id: RenderId,
        site: PaintSite,
        inputs: &PaintInputs<'_>,
    ) -> WalkReport {
        let cull = site.cull;
        let pinned = WalkReport::of(Reach::Pinned, cull);
        let Some(render_node) = self.render_tree.get(node_id) else {
            return WalkReport::of(Reach::Nothing, cull);
        };
        // The reaches kept of its children may be learned again here.
        composer.work.reach.blocks.forget(node_id);
        // A node whose last paint panicked is called again by a paint alone, which runs all of
        // what it draws, and only for a mark of its own (ADR-0478 §3): the mark is left for the
        // paint that follows to find.
        if self.paint_poison.contains(node_id) {
            return pinned;
        }
        match self.enter_node(composer, node_id, render_node, inputs) {
            NodeStep::Passed(reach) => return WalkReport::of(reach, cull),
            NodeStep::Hole => return pinned,
            NodeStep::Records(_) => {}
        }
        let recorded_fragment =
            self.record_node(composer, node_id, render_node, site, RecordedFor::Measure);
        let Some(recorded_fragment) = recorded_fragment else {
            return pinned;
        };
        composer.note_measured();
        // Plain values of the framework: a clip target is resolved to its path by now.
        composer.work.own_effects.clear();
        let RecordedFragment {
            start,
            end,
            own,
            read_anchor,
            inside,
        } = recorded_fragment;
        let around = inside.around;
        let mut standing = Standing::from(inside);
        // Where the fragment stood outside each moved space open now.
        let mut stood: SmallVec<[Standing; 1]> = SmallVec::new();
        let children = render_node.children().len();
        let mut painted_children = PaintedChildren::default();
        let mut reach = FragmentReach::new(cull, own);
        // Whether the walk came to something that only a paint bounds: the rest of the
        // fragment says no more.
        let stopped = 'fragment: {
            for at in start..end {
                let Standing {
                    origin,
                    space,
                    anchor,
                    scrolled,
                } = standing;
                let Some(op) = composer.take_op(at) else {
                    break;
                };
                let (slots, offset_override) = match op {
                    // What the recorder could not drop.
                    FragmentOp::Run(held) => {
                        composer.let_go(node_id, FragmentOp::Run(held));
                        continue;
                    }
                    FragmentOp::Measured(extent) => {
                        reach.add(Reach::of_run(Some(extent)));
                        continue;
                    }
                    FragmentOp::Unplaced => {
                        reach.add(Reach::Unbounded);
                        continue;
                    }
                    FragmentOp::Unmeasured => break 'fragment true,
                    FragmentOp::Push(scope) => {
                        let does = reach.open_scope(&scope, origin);
                        painted_children.open_scope(&scope);
                        composer.let_go(node_id, FragmentOp::Push(scope));
                        if does == ScopeReach::Pinned {
                            break 'fragment true;
                        }
                        continue;
                    }
                    FragmentOp::PushMove(by, track) => {
                        reach.open_scroll(by, track.as_deref());
                        painted_children.open_transform();
                        stood.push(standing);
                        standing = Standing {
                            scrolled: track.as_ref().map(|track| composer.scrolls(track)),
                            ..standing.in_moved_space(by)
                        };
                        continue;
                    }
                    FragmentOp::PushTransform(_) => {
                        reach.open_transform();
                        painted_children.open_transform();
                        continue;
                    }
                    FragmentOp::Pop => {
                        if reach.is_in_move() {
                            standing = stood.pop().unwrap_or(standing);
                        }
                        reach.close();
                        painted_children.close_scope();
                        continue;
                    }
                    FragmentOp::Children(slots) => (slots, None),
                    FragmentOp::ChildAt { index, offset } => (index..index + 1, Some(offset)),
                    // How far it reaches is the same in whichever space it is recorded.
                    FragmentOp::ChildInOwnSpace(index, _) => (index..index + 1, None),
                };
                for index in slots {
                    painted_children.paint(index);
                    let Some((child_id, child)) = reach.in_sight(
                        self.sight_of_child(node_id, render_node, index),
                        scrolled.is_some(),
                    ) else {
                        continue;
                    };
                    // What is drawn under a transform is bounded by no measure.
                    if child.is_repaint_boundary() || child.is_placed_under_transform() {
                        break 'fragment true;
                    }
                    let cull = reach.cull();
                    let site = PaintSite {
                        origin: origin + offset_override.unwrap_or_else(|| child.offset()),
                        space,
                        anchor,
                        placed_as_before: false,
                        cull,
                        scrolled,
                        around,
                    };
                    let measured =
                        self.measure_child(composer, child_id, child, site, children, inputs);
                    reach.add_child(measured);
                }
            }
            false
        };
        if stopped {
            composer.abandon_fragment(node_id, start);
            return pinned;
        }
        composer.end_fragment(start);
        // Only of a whole fragment: the paint that follows a measure that stopped keeps the
        // order itself, or none where the order is plain.
        self.keep_child_order(composer, node_id, &mut painted_children, children);
        reach.finish(read_anchor)
    }

    /// Measures the child `child_id` of a parent of `children` that a measure walks, and
    /// keeps what it learned where a paint of the parent would: under a clip, of a child with
    /// siblings. So the paint that follows a measure no bound came of reads what it learned
    /// of each child and measures none of them again.
    fn measure_child(
        &self,
        composer: &mut FragmentComposer<'_, '_, '_>,
        child_id: RenderId,
        child: &RenderNode,
        site: PaintSite,
        children: usize,
        inputs: &PaintInputs<'_>,
    ) -> WalkReport {
        let PaintSite { origin, cull, .. } = site;
        if children <= 1 || cull == Cull::Open {
            composer.work.reach.forget(child_id);
            return self.measure_subtree(composer, child_id, site, inputs);
        }
        let owes = child.owes_paint_work();
        if let Some(kept) = composer.work.reach.kept(child_id, owes, origin, cull) {
            return kept;
        }
        let measured = self.measure_subtree(composer, child_id, site, inputs);
        composer.work.reach.keep(child_id, origin, measured)
    }
}
