//! A layout that begins at the changed node and ends where a size stays (ADR-0643).
//!
//! A mark climbs to the nearest relayout boundary, since any node on the way may come out with
//! another size. Most do not: a counter that goes from 41 to 42 keeps its width, and every node
//! above it would lay out its children to find what it holds already. So the batch first lays out
//! each node that asked, under the constraints it has. Where the size comes out as it was, all that
//! its parent took from it stands, and with it every layout above; where it does not, the parent is
//! next. A boundary no change reached is not laid out.
//!
//! What a parent takes from a child besides its size is a dependency of its own, left as a flag on each
//! node it went through, which sends the climb on to the parent: a line
//! ([`RenderFlags::LINE_READ`](crate::storage::RenderFlags::LINE_READ)), an intrinsic or dry answer
//! ([`RenderFlags::ANSWER_TAKEN`](crate::storage::RenderFlags::ANSWER_TAKEN)) and a size asked for more
//! than once in one layout ([`RenderFlags::SIZED_AGAIN`](crate::storage::RenderFlags::SIZED_AGAIN)). Of the
//! last a node holds one answer alone, and so may all below it: the climb begins above that node.

use flui_foundation::RenderId;
use smallvec::SmallVec;

use super::{PipelineOwner, poison::LayoutFailureKind};
use crate::{
    constraints::BoxConstraints,
    error::RenderError,
    pipeline::dirty::DirtyNode,
    storage::{ErasedConstraints, RenderNode},
};

/// The most layouts one batch spends on finding where its changes end.
const MOST_LAYOUTS: usize = 32;

/// What the layout of one node above an origin came to.
enum Outcome {
    /// Its parent would find what it holds.
    Stands,
    /// Its parent may lay out otherwise.
    Moved,
    /// The node is not laid out alone: the boundary lays out whole, as if nothing had been tried.
    Refused,
}

/// Where the layouts of an origin begin, and where they end at the latest.
struct Climb {
    /// The origin, or the first node over it whose size says all its parent took.
    from: RenderId,
    boundary: RenderId,
}

/// A change that ended below its boundary.
struct Contained {
    /// The node whose size stayed.
    at: RenderId,
    boundary: RenderId,
}

impl PipelineOwner {
    /// Lays out from `origins` up, and takes the layout mark off each boundary of `batch` whose
    /// changes all ended below it, so that the batch passes it by. Any other keeps its mark.
    ///
    /// Each layout is one its boundary would have run: a node laid out here is served from what it
    /// holds when the boundary comes to it, unless it is given other constraints then.
    pub(super) fn lay_out_from_origins(
        &mut self,
        origins: &mut [RenderId],
        batch: &[DirtyNode],
        paint_queued: &mut bool,
    ) {
        // A queued boundary with no origin of its own is not one a mark ended at.
        if origins.is_empty() || batch.len() > origins.len() {
            return;
        }
        // A node that lays out takes the marked ones below it along.
        origins.sort_unstable_by_key(|&id| {
            self.render_tree
                .get(id)
                .map_or(usize::MAX, |node| usize::from(node.depth()))
        });

        let mut contained: SmallVec<[Contained; 4]> = SmallVec::new();
        let mut whole: SmallVec<[RenderId; 4]> = SmallVec::new();
        let mut layouts = 0;
        for &origin in &*origins {
            // Laid out below an origin above it.
            if self
                .render_tree
                .get(origin)
                .is_some_and(|node| !node.needs_layout())
            {
                continue;
            }
            let Climb { from, boundary } = match self.climb_from(origin, batch) {
                Ok(climb) => climb,
                // No telling whose it is.
                Err(None) => return,
                Err(Some(boundary)) => {
                    whole.push(boundary);
                    continue;
                }
            };
            if whole.contains(&boundary) {
                continue;
            }
            let mut at = from;
            loop {
                if at == boundary || layouts == MOST_LAYOUTS {
                    whole.push(boundary);
                    break;
                }
                let Some(parent) = self.render_tree.parent(at) else {
                    whole.push(boundary);
                    break;
                };
                layouts += 1;
                match self.lay_out_alone(at, parent, paint_queued) {
                    Outcome::Stands => {
                        contained.push(Contained { at, boundary });
                        break;
                    }
                    Outcome::Moved => at = parent,
                    Outcome::Refused => {
                        whole.push(boundary);
                        break;
                    }
                }
            }
        }

        for Contained { at, boundary } in contained {
            if whole.contains(&boundary) {
                continue;
            }
            let mut above = at;
            while above != boundary
                && let Some(parent) = self.render_tree.parent(above)
                && let Some(node) = self.render_tree.get(parent)
            {
                node.clear_needs_layout();
                above = parent;
            }
        }
    }

    /// The way to the boundary of `batch` the mark of `origin` ended at. An error where a node on it
    /// holds no layout that could stand, with the boundary if there is one.
    ///
    /// A boundary under marked nodes is not the end where another of `batch` lies above them: a mark
    /// went past it, and only the one above lays out what is between.
    fn climb_from(&self, origin: RenderId, batch: &[DirtyNode]) -> Result<Climb, Option<RenderId>> {
        let mut can_stand = true;
        let mut from = origin;
        let mut at = origin;
        let mut found = Err(None);
        while let Some(node) = self.render_tree.get(at)
            && (matches!(found, Err(None)) || node.needs_layout())
        {
            can_stand &= node.needs_layout()
                && node.holds_healthy_layout()
                && self.layout_poison.failed_attempt(at).is_none();
            if batch.iter().any(|entry| entry.id == at) {
                let boundary = at;
                found = if can_stand {
                    Ok(Climb { from, boundary })
                } else {
                    Err(Some(boundary))
                };
            }
            let Some(parent) = self.render_tree.parent(at) else {
                break;
            };
            // The climb would go on over it whatever its size.
            if node.is_sized_again() || (from == at && node.tells_parent_more_than_size()) {
                from = parent;
            }
            at = parent;
        }
        found
    }

    /// Lays `id` out under the constraints `parent` gave it, and queues its paint.
    fn lay_out_alone(
        &mut self,
        id: RenderId,
        parent: RenderId,
        paint_queued: &mut bool,
    ) -> Outcome {
        let Some((constraints, size)) = self
            .render_tree
            .get(id)
            .zip(self.render_tree.get(parent))
            .filter(|(node, parent_node)| {
                node.was_placed_by(parent, parent_node.layout_generation())
            })
            .and_then(|(node, _)| box_layout_of(node))
        else {
            return Outcome::Refused;
        };
        let span = tracing::trace_span!(target: "flui.frame", "layout_root", node = %id).entered();
        let (laid_out, reports) = self.layout_relayout_root(id, constraints, paint_queued, true);
        let new_size = match laid_out {
            Ok(new_size) => new_size,
            Err(error) => {
                drop(reports);
                self.poison_tried(id, constraints, &error);
                return Outcome::Refused;
            }
        };
        *paint_queued |= self.scheduler.commit_needs_paint(&self.render_tree, id);
        reports.resume();
        drop(span);
        let Some(node) = self.render_tree.get(id) else {
            return Outcome::Refused;
        };
        if node.needs_layout() || !node.holds_healthy_layout() {
            Outcome::Refused
        } else if new_size == size && !node.tells_parent_more_than_size() {
            Outcome::Stands
        } else {
            Outcome::Moved
        }
    }

    /// Poisons `id` where its layout failed for good, as the walk of its parent would, which comes next
    /// and serves a stand-in without running it again. A failure that may pass is left to that walk.
    fn poison_tried(&mut self, id: RenderId, constraints: BoxConstraints, error: &RenderError) {
        let kind = LayoutFailureKind::of(error);
        if error.is_recoverable_layout_error() || kind != LayoutFailureKind::Structural {
            return;
        }
        let attempt = Some(ErasedConstraints::from(constraints));
        if (self.layout_poison.note_failure(id, kind, attempt)).is_none() {
            return;
        }
        if let Some(node) = self.render_tree.get(id) {
            node.clear_needs_layout();
        }
        tracing::error!(
            %id,
            ?error,
            "layout poison engaged: the layout failed with a structural error; the node is skipped \
             in later layout passes until freshly invalidated (mark_needs_layout) or reassembled.",
        );
    }
}

/// The constraints and the size of the layout a box holds.
fn box_layout_of(node: &RenderNode) -> Option<(BoxConstraints, flui_foundation::geometry::Size)> {
    let state = node.as_box()?.state();
    Some((*state.constraints()?, state.geometry()?))
}
