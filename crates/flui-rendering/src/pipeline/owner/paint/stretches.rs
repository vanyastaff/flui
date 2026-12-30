//! Which part of a content each child's paint left, so that a repaint of the content takes it
//! over whole where nothing changed (ADR-0304 §2).
//!
//! A paint of a boundary appends the entries of each subtree side by side, so what a child of a
//! parent with several left is one [`Stretch`] of the content. The next paint of the content
//! comes to the child again. What a walk of the child records follows from the state of the
//! render objects below it, their layout, and the [`Spot`] the child is painted at. So where the
//! child owes no paint work and stands at the same spot, the stretch is copied out of the content
//! published before, and no render object of the subtree is called.
//!
//! What may change under a child without a mark that reaches it forgets the reach kept of it, and
//! unsettles its stretch at the same points ([`ReachCache`](super::reach::ReachCache)): a queued
//! boundary below it, a composited-layer update. An unsettled stretch is walked again, and still
//! says where the ones inside it lay.
//!
//! A stretch says where it begins in the stretch around it, and that one in the one around it, so
//! a subtree that lands at another place of the content keeps the stretches inside it as they
//! are. The walk carries both places down ([`Around`]). Each also names the paint it was left by:
//! a stretch counts only where the last walk of the one around it left it there too. A child its
//! parent did not paint for a while, or painted into a content that was never published, names
//! another paint than the content it is looked up in, and is walked.

use std::cell::Cell;
use std::ops::Range;

use flui_foundation::geometry::Offset;
use flui_foundation::{RenderId, SlotSet};
use rustc_hash::FxHashMap;

use super::super::eviction::evict_records;
use super::reach::{Cull, Walked};
use super::{AnchorFrame, PaintSite};

/// A place in what a paint makes of a boundary: how much of each of its lists stands before it.
/// Also the length of a part of it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Place {
    pub(super) entries: u32,
    pub(super) effect_slots: u32,
    pub(super) followers: u32,
    pub(super) children: u32,
}

impl Place {
    /// The place after `entries` entries, `effect_slots` effect slots, `followers` followers and
    /// `children` child slots.
    pub(super) fn after(
        entries: usize,
        effect_slots: usize,
        followers: usize,
        children: usize,
    ) -> Self {
        let narrow = |count: usize| {
            u32::try_from(count).expect("BUG: a content holds fewer than 2^32 entries")
        };
        Self {
            entries: narrow(entries),
            effect_slots: narrow(effect_slots),
            followers: narrow(followers),
            children: narrow(children),
        }
    }

    /// The part of the list `of` names that lies between `self` and `end`.
    pub(super) fn run(self, end: Self, of: impl Fn(Self) -> u32) -> Range<usize> {
        of(self) as usize..of(end) as usize
    }

    /// Combines two places list by list.
    fn with(self, other: Self, of: impl Fn(u32, u32) -> u32) -> Self {
        Self {
            entries: of(self.entries, other.entries),
            effect_slots: of(self.effect_slots, other.effect_slots),
            followers: of(self.followers, other.followers),
            children: of(self.children, other.children),
        }
    }

    /// The place as far past `self` as `inside` says.
    pub(super) fn past(self, inside: Self) -> Self {
        self.with(inside, |start, inside| start + inside)
    }

    /// How far `self` lies past `start`, which does not come after it.
    pub(super) fn since(self, start: Self) -> Self {
        self.with(start, |end, start| {
            debug_assert!(start <= end, "BUG: a paint only adds to a content");
            end.saturating_sub(start)
        })
    }
}

/// Which paint of a content left something, among all an owner made. Never the same for two.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(in crate::pipeline::owner) struct PaintSerial(u64);

/// Hands out the serials of an owner's paints. The owner keeps it apart from the collections a pass
/// works in, which a pass that unwinds takes with it.
#[derive(Debug, Default)]
pub(in crate::pipeline::owner) struct PaintSerials(Cell<u64>);

impl PaintSerials {
    pub(super) fn next(&self) -> PaintSerial {
        let next = self.0.get();
        let after = next.checked_add(1);
        self.0
            .set(after.expect("BUG: an owner makes fewer than 2^64 contents"));
        PaintSerial(next)
    }
}

/// What a walk of a subtree takes from around it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Spot {
    origin: Offset,
    space: Offset,
    anchor: Option<AnchorFrame>,
    cull: Cull,
}

impl From<PaintSite> for Spot {
    fn from(site: PaintSite) -> Self {
        // Every field is named, so that one added to a site is either one of the spot or said not
        // to be: whether the flags of the nodes above clear the chunks of the subtree, and where
        // it lies in the content, change nothing it records.
        let PaintSite {
            origin,
            space,
            anchor,
            placed_as_before: _,
            cull,
            around: _,
        } = site;
        Self {
            origin,
            space,
            anchor,
            cull,
        }
    }
}

/// Where a stretch begins in the content published before, and the paint that last walked what
/// is in it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Before {
    pub(super) at: Place,
    pub(super) walked_in: PaintSerial,
}

/// Where the stretch a node is painted in begins: in the content published before, where that
/// one holds it, and in the one being built.
#[derive(Clone, Copy, Debug)]
pub(super) struct Around {
    /// The child whose stretch it is, `None` for the whole content.
    pub(super) of: Option<RenderId>,
    /// `None` where nothing says where what the node painted before lies.
    pub(super) before: Option<Before>,
    pub(super) now: Place,
}

impl Around {
    /// The place `at` of a content, which is the same in every paint of it; `published` is the
    /// paint that left the one published before.
    pub(super) fn content(at: Place, published: Option<PaintSerial>) -> Self {
        Self {
            of: None,
            before: published.map(|walked_in| Before { at, walked_in }),
            now: at,
        }
    }
}

/// What the last paint of a child left in the content.
#[derive(Clone, Copy, Debug)]
pub(super) struct Stretch {
    /// The child whose stretch is the one around it. Which children leave one follows the number of
    /// their siblings, so it may be another in the next paint.
    pub(super) within: Option<RenderId>,
    /// Where it begins in the stretch around it.
    pub(super) start: Place,
    pub(super) len: Place,
    /// Where the child was painted. `None` once something below the child may have changed without a
    /// mark that reaches it: the stretch is unsettled.
    pub(super) spot: Option<Spot>,
    /// What the walk learned of the child.
    pub(super) walked: Walked,
    /// The paint that put it where it is, by a walk of the child or a copy.
    pub(super) left_by: PaintSerial,
    /// The paint that last walked the child, which put the stretches inside it where they are.
    pub(super) walked_in: PaintSerial,
}

// One for each child in a content that has siblings there.
const _: () = assert!(size_of::<Stretch>() == 256);

/// The stretches of the children painted beside others, by child.
#[derive(Debug, Default)]
pub(super) struct Stretches(FxHashMap<RenderId, Stretch>);

impl Stretches {
    /// What `child` left in the stretch around it that `around` last walked, with where that lies
    /// in its content.
    pub(super) fn left_in(&self, around: Around, child: RenderId) -> Option<(Before, &Stretch)> {
        let before = around.before?;
        let stretch = (self.0.get(&child))
            .filter(|stretch| stretch.within == around.of && stretch.left_by == before.walked_in)?;
        let before = Before {
            at: before.at.past(stretch.start),
            walked_in: stretch.walked_in,
        };
        Some((before, stretch))
    }

    pub(super) fn keep(&mut self, child: RenderId, stretch: Stretch) {
        self.0.insert(child, stretch);
    }

    /// Notes that the paint `by` copied the stretch of `child` to `start` of the one around it.
    pub(super) fn copied(&mut self, child: RenderId, start: Place, by: PaintSerial) {
        if let Some(stretch) = self.0.get_mut(&child) {
            stretch.start = start;
            stretch.left_by = by;
        }
    }

    /// Drops the stretch of `child`, which the content holds no more or holds twice.
    pub(super) fn forget(&mut self, child: RenderId) {
        if !self.0.is_empty() {
            self.0.remove(&child);
        }
    }

    /// Notes that something below `child` may have changed without a mark that reaches it.
    pub(super) fn unsettle(&mut self, child: RenderId) {
        if !self.0.is_empty()
            && let Some(stretch) = self.0.get_mut(&child)
        {
            stretch.spot = None;
        }
    }

    /// Drops the stretches of the nodes in `removed`, which left the tree.
    pub(super) fn evict(&mut self, removed: &SlotSet<RenderId>) {
        evict_records(&mut self.0, removed, |_, _| {});
    }

    pub(super) fn clear(&mut self) {
        self.0.clear();
    }
}
