//! Where a scope lands that has no bound in its own space: each part of it read through the whole
//! chain, down to the parts that have one.
//!
//! What a camera shows is bounded on the surface alone ([`Camera`](super::camera::Camera)), so a
//! version stores no bound of a boundary that holds one, and the footprint of that boundary, or of
//! an effect above the camera, would be all the clips around it allow.

use smallvec::SmallVec;

use super::chain::{Chain, Steps};
use super::links::{Link, Links};
use super::reach::Reach;
use super::scope::Scope;
use super::{Geometry, ToSurface};
use crate::scene::content::{BoundaryContent, Entry, EntryIndex};
use crate::scene::id::NodeKey;
use crate::scene::version::Address;

/// How many effects and slots one footprint reads at most before it is taken to have no bound: far
/// past what a page draws, and less work than the window it saves.
const MOST_READ: usize = 1024;

/// A space the walk is inside of: a boundary's own, or the one under an effect.
struct Open {
    node: NodeKey,
    /// The chain into it, with the steps of its own effect alone: those further out are taken as
    /// the walk leaves what they belong to.
    chain: Chain,
    /// How many steps stood before its own.
    steps: usize,
    /// Its effects and slots not read yet, as positions in the content's
    /// [`BoundaryContent::structural`].
    left: std::ops::Range<usize>,
    /// Where the first effect among those stands among the content's effects.
    next_effect: usize,
    /// Where what was read lands, before the steps of `chain`.
    out: Reach,
}

impl<'v> Geometry<'v> {
    /// `reach`, where `scope`, that of `entry` of `key` or for `None` of all of `key`, lands as its
    /// space bounds it; where that bounds nothing, what its parts land in instead, unless they have
    /// no bound either.
    ///
    /// What a camera shows is bounded on the surface alone ([`Camera`](super::camera::Camera)), so a
    /// version stores no bound of a boundary that holds one, and the footprint of that boundary, or
    /// of an effect above the camera, would be all the clips around it allow.
    #[inline]
    pub(super) fn closer(
        self,
        reach: Reach,
        scope: Scope,
        key: NodeKey,
        entry: Option<EntryIndex>,
    ) -> Reach {
        if scope.local != Reach::Unbounded || reach == Reach::Nothing {
            return reach;
        }
        match self.reach_by_part(key, entry) {
            Reach::Unbounded => reach,
            by_part => by_part,
        }
    }

    /// Where `entry` of `key`, or for `None` all of `key`, lands on the surface: the
    /// union of its parts, each taken from its stored bound where it has one and else read by its
    /// own parts. [`Reach::Unbounded`] where a part of its own has none, or it holds more than
    /// [`MOST_READ`] to read; nothing when the node is not attached.
    #[cold]
    fn reach_by_part(self, key: NodeKey, entry: Option<EntryIndex>) -> Reach {
        let mut links = Links::new();
        if self.node_links(key, &mut links, 0).is_err() {
            return Reach::Nothing;
        }
        let content = self.record(key).content();
        let mut steps = Steps::default();
        let mut open: SmallVec<[Open; 4]> = SmallVec::new();
        let around = match entry {
            None => {
                let around = Chain::SURFACE.extend(&links, &mut steps);
                open.push(Self::inside_boundary(key, content, around, steps.len()));
                around
            }
            Some(entry) => {
                let Some(position) = content.effect_position(entry) else {
                    return match &content.entries()[entry.get()] {
                        Entry::Slot { node, .. } => self.reach_by_part(node.key(), None),
                        Entry::Chunk { .. } | Entry::Effect { .. } => Reach::Unbounded,
                    };
                };
                self.content_links(key, entry, &mut links, 0);
                let around = Chain::SURFACE.extend(&links, &mut steps);
                let left = under(content, position);
                open.push(self.inside_effect(key, content, position, left, around, &mut steps));
                around
            }
        };
        let mut read = 0;
        while let Some(space) = open.last_mut() {
            let content = self.record(space.node).content();
            // What lands anywhere takes no more.
            let next = (space.left.next()).filter(|_| space.out != Reach::Unbounded);
            let Some(at) = next else {
                let out = space.chain.outward(self, &steps, space.out);
                steps.truncate(space.steps);
                open.pop();
                match open.last_mut() {
                    Some(space) => space.out = space.out.union(out),
                    None => return around.outward(self, &steps, out),
                }
                continue;
            };
            if read == MOST_READ {
                return Reach::Unbounded;
            }
            read += 1;
            let index = content.structural()[at];
            match &content.entries()[index.get()] {
                Entry::Slot { node, .. } => {
                    let child = node.key();
                    let record = self.record(child);
                    let chain = space.chain.placed(record.placement());
                    let scope = record.scope();
                    if scope.local == Reach::Unbounded {
                        let inner =
                            Self::inside_boundary(child, record.content(), chain, steps.len());
                        open.push(inner);
                    } else {
                        space.out = space.out.union(chain.draws(scope));
                    }
                }
                Entry::Effect { .. } => {
                    let position = space.next_effect;
                    space.next_effect = content.effect_after(position);
                    let left = under(content, position);
                    space.left.start = left.end;
                    let drawn = (content.effect_draws(position))
                        .filter(|_| self.reads_as_kept(ToSurface::STORED))
                        .filter(|drawn| drawn.local != Reach::Unbounded);
                    if let Some(drawn) = drawn {
                        space.out = space.out.union(space.chain.draws(drawn));
                    } else {
                        let (node, chain) = (space.node, space.chain);
                        let inner =
                            self.inside_effect(node, content, position, left, chain, &mut steps);
                        open.push(inner);
                    }
                }
                Entry::Chunk { .. } => {
                    unreachable!("BUG: a content lists a chunk among its effects and slots")
                }
            }
        }
        unreachable!("BUG: the walk answers as it leaves the space it began in")
    }

    /// The space of `node`, whose chain is `chain`.
    fn inside_boundary(
        node: NodeKey,
        content: &BoundaryContent,
        chain: Chain,
        steps: usize,
    ) -> Open {
        let chain = chain.without_steps();
        Open {
            node,
            chain,
            steps,
            left: 0..content.structural().len(),
            next_effect: 0,
            out: chain.draws(content.top_chunks()),
        }
    }

    /// The space under the effect at `position` of `node`, which stands in the one of `around` and
    /// holds the entries `left`.
    fn inside_effect(
        self,
        node: NodeKey,
        content: &'v BoundaryContent,
        position: usize,
        left: std::ops::Range<usize>,
        around: Chain,
        steps: &mut Steps,
    ) -> Open {
        let effect = content.effect_scope(position);
        let at = Address {
            node,
            entry: effect.entry,
        };
        let mut links = Links::new();
        self.effect_links(content.layer_at(position), at, &mut links, 0);
        let before = steps.len();
        let chain = around.without_steps().extend(&links, steps);
        // Nothing under it adds to what the effect itself changes everywhere.
        let covered = (links.steps().iter()).any(|link| matches!(link, Link::Everywhere));
        Open {
            node,
            chain,
            steps: before,
            left: if covered { left.end..left.end } else { left },
            next_effect: position + 1,
            out: if covered {
                Reach::Nothing
            } else {
                chain.draws(effect.level.chunks)
            },
        }
    }
}

/// Where the effects and slots under the effect at `position` of `content` stand among all of them.
fn under(content: &BoundaryContent, position: usize) -> std::ops::Range<usize> {
    let effect = content.effect_scope(position);
    let all = content.structural();
    let from = all.partition_point(|index| *index <= effect.entry);
    let to = from + all[from..].partition_point(|index| index.get() < effect.end());
    from..to
}
