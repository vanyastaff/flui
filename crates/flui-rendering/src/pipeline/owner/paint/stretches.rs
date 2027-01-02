//! Which part of a content each child's paint left, so that a repaint of the content takes it
//! over whole where nothing changed (ADR-0304 §2).
//!
//! A paint of a boundary appends the entries of each subtree side by side, so what a child of a
//! parent with several left, and one painted in a space of its own, is one [`Stretch`] of the content. The next paint of the content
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
use flui_foundation::{PagedSlab, RenderId, SlotSet};
use rustc_hash::FxHashMap;

use super::super::eviction::evict_records;
use super::reach::{Cull, Reach, WalkReport};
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
    /// Where the root render object paints into the frame, where it is no boundary: past the layer of
    /// the frame's own.
    pub(super) const IN_FRAME: Self = Self {
        entries: 1,
        effect_slots: 0,
        followers: 0,
        children: 0,
    };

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
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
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
    surroundings: Surroundings,
}

/// What a [`Spot`] says besides the origin. The children of one parent mostly have the same, so the
/// stretches kept of them share it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Surroundings {
    space: Offset,
    anchor: Option<AnchorFrame>,
    cull: Cull,
    is_scrolled: bool,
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
            scrolled,
            around: _,
        } = site;
        Self {
            origin,
            surroundings: Surroundings {
                space,
                anchor,
                cull,
                is_scrolled: scrolled.is_some(),
            },
        }
    }
}

impl Spot {
    /// The site to paint the child at again, in the part of a content that `around` names. `None`
    /// where what is around it is not told by the spot: a track moves the space, or the paint anchor
    /// is outside the content, which may have moved since.
    pub(super) fn site(self, around: Around) -> Option<PaintSite> {
        let Surroundings {
            space,
            anchor,
            cull,
            is_scrolled,
        } = self.surroundings;
        (!is_scrolled && anchor.is_none_or(|anchor| anchor.local)).then_some(PaintSite {
            origin: self.origin,
            space,
            anchor,
            placed_as_before: true,
            cull,
            scrolled: None,
            around,
        })
    }

    /// Whether a track moves the space then or `now`, each paint another one.
    pub(super) fn is_scrolled(&self, now: &Self) -> bool {
        self.surroundings.is_scrolled || now.surroundings.is_scrolled
    }

    /// Whether a walk of the subtree that was painted here, and `reached` that far, records the
    /// same at `now`. `slots` says that it slotted a repaint boundary, whose record names the
    /// space.
    pub(super) fn records_alike(&self, now: &Self, reached: Reach, slots: bool) -> bool {
        let (then, here) = (&self.surroundings, &now.surroundings);
        let named = slots || then.anchor.is_some() || here.anchor.is_some();
        stands_at(self.origin, now.origin)
            && (!named || stands_at(then.space, here.space) && then.anchor == here.anchor)
            && (then.cull.stands_at(here.cull)
                || then.cull.shows_all(reached) && here.cull.shows_all(reached))
    }
}

/// Whether `there` is the place `here` is. A place in a moved space is a difference of two large
/// numbers that a scroll changed both of, so it comes back within their rounding and not exactly.
/// Each is held against the place something was recorded at, so what is let through does not add up.
pub(super) fn stands_at(here: Offset, there: Offset) -> bool {
    const ROUNDING: f64 = 1.0 / 1_048_576.0;
    (here.dx - there.dx).abs() <= ROUNDING && (here.dy - there.dy).abs() <= ROUNDING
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
    /// their siblings and the space they are painted in, so it may be another in the next paint.
    pub(super) within: Option<RenderId>,
    /// Where it begins in the stretch around it.
    pub(super) start: Place,
    pub(super) len: Place,
    /// What the walk learned of the child.
    pub(super) report: WalkReport,
    /// The paint that put it where it is, by a walk of the child or a copy.
    pub(super) left_by: PaintSerial,
    /// The paint that last walked the child, which put the stretches inside it where they are.
    pub(super) walked_in: PaintSerial,
}

/// A [`Stretch`] as kept.
#[derive(Clone, Copy, Debug)]
struct CachedStretch {
    stretch: Stretch,
    /// The origin of its spot.
    origin: Offset,
    /// The key of the rest of its spot in [`Stretches::surroundings`]. `None` once something below
    /// the child may have changed without a mark that reaches it: the stretch is unsettled.
    surroundings: Option<u32>,
}

// One for each child in a content that has siblings there or a space of its own.
const _: () = assert!(size_of::<CachedStretch>() == 168);

/// Fewer stretches than these are not worth a search for the ones out of use.
const FEWEST_DROPPED: usize = 64;

/// The stretches of the children painted beside others or in a space of their own, by child.
///
/// A child that shows nothing is forgotten, and what was kept of the children inside it is out of
/// use with it, but nobody comes to each of them; nor does a paint to each child of a run that the
/// clips hide whole. A pass starts by dropping those once they may be half of what there is
/// ([`Self::drop_out_of_use`]), so a page scrolled from end to end keeps the stretches of about
/// what shows and not of all it showed.
#[derive(Debug, Default)]
pub(super) struct Stretches {
    at: FxHashMap<RenderId, u32>,
    kept: PagedSlab<CachedStretch>,
    /// What the spots of the stretches share, each with the number of stretches that name it.
    surroundings: PagedSlab<(Surroundings, u32)>,
    /// The surroundings of the stretch kept last, which the next one mostly has too.
    last: Option<u32>,
    /// Emptied room for the children [`Self::drop_out_of_use`] finds.
    out_of_use: Vec<RenderId>,
    /// How many stretches there are when it looks for them again.
    next_drop: usize,
    /// How many there were when the last pass started.
    at_last_pass: usize,
    /// Emptied room for the paints that left the contents published.
    contents: Vec<PaintSerial>,
}

impl Stretches {
    /// What `child` left in the stretch around it that `around` last walked, with where that lies
    /// in its content and where the child was painted: `None` while the stretch is unsettled.
    pub(super) fn left_in(
        &self,
        around: Around,
        child: RenderId,
    ) -> Option<(Before, Stretch, Option<Spot>)> {
        let before = around.before?;
        let kept = self.of(child)?;
        let stretch = kept.stretch;
        if stretch.within != around.of || stretch.left_by != before.walked_in {
            return None;
        }
        let before = Before {
            at: before.at.past(stretch.start),
            walked_in: stretch.walked_in,
        };
        let spot = self.spot(kept);
        Some((before, stretch, spot))
    }

    /// The stretch of `child` in the content that the paint `painted_in` left, with where it lies
    /// there and where the child was painted: `None` while it is unsettled, or lies in no content of
    /// that paint.
    pub(super) fn standing(
        &self,
        child: RenderId,
        painted_in: PaintSerial,
    ) -> Option<(Before, Stretch, Spot)> {
        let kept = self.of(child)?;
        let spot = self.spot(kept)?;
        let stretch = kept.stretch;
        let (mut at, mut inner) = (stretch.start, stretch);
        while let Some(around) = inner.within {
            let outer = self.of(around)?.stretch;
            if outer.walked_in != inner.left_by {
                return None;
            }
            at = outer.start.past(at);
            inner = outer;
        }
        let before = Before {
            at,
            walked_in: stretch.walked_in,
        };
        (inner.left_by == painted_in).then_some((before, stretch, spot))
    }

    /// Where the child of `kept` was painted, `None` while its stretch is unsettled.
    fn spot(&self, kept: &CachedStretch) -> Option<Spot> {
        kept.surroundings.map(|at| Spot {
            origin: kept.origin,
            surroundings: self.surroundings[at as usize].0,
        })
    }

    /// Notes that the paint `by` walked `child` again where it stands, and left as much there.
    pub(super) fn walked_again(&mut self, child: RenderId, by: PaintSerial) {
        if let Some(&at) = self.at.get(&child) {
            self.kept[at as usize].stretch.walked_in = by;
        }
    }

    fn of(&self, child: RenderId) -> Option<&CachedStretch> {
        self.at.get(&child).map(|&at| &self.kept[at as usize])
    }

    /// Keeps `stretch` of `child`, painted at `spot`, in place of the one before.
    pub(super) fn keep(&mut self, child: RenderId, stretch: Stretch, spot: Spot) {
        let kept = CachedStretch {
            stretch,
            origin: spot.origin,
            surroundings: Some(self.share(spot.surroundings)),
        };
        if let Some(&at) = self.at.get(&child) {
            let replaced = std::mem::replace(&mut self.kept[at as usize], kept);
            self.release(replaced.surroundings);
            return;
        }
        let at = key(self.kept.insert(kept));
        self.at.insert(child, at);
    }

    /// The key of `surroundings` as kept, named once more.
    fn share(&mut self, surroundings: Surroundings) -> u32 {
        let last = self
            .last
            .filter(|&last| self.surroundings[last as usize].0 == surroundings);
        let at = last.unwrap_or_else(|| key(self.surroundings.insert((surroundings, 0))));
        self.surroundings[at as usize].1 += 1;
        self.last = Some(at);
        at
    }

    /// Notes that a stretch no longer names the surroundings kept as `at`.
    fn release(&mut self, at: Option<u32>) {
        let Some(at) = at else {
            return;
        };
        let users = &mut self.surroundings[at as usize].1;
        *users -= 1;
        if *users == 0 {
            self.surroundings.try_remove(at as usize);
            if self.last == Some(at) {
                self.last = None;
            }
        }
    }

    /// Drops the stretches no lookup answers with: the content or the stretch around it was dropped,
    /// or painted since without coming to the child. Looks for them once there are twice as many as
    /// were left the last time or as one pass added since. `contents` names the paint that left each
    /// content published.
    ///
    /// Made between two passes, when no content is half painted.
    pub(super) fn drop_out_of_use(&mut self, contents: impl Iterator<Item = PaintSerial>) {
        // What the last pass added shows, so a look right after a page was built would come to each
        // child of it and drop none.
        let added = self.kept.len().saturating_sub(self.at_last_pass);
        self.at_last_pass = self.kept.len();
        self.next_drop = self.next_drop.max(2 * added);
        if self.kept.len() < self.next_drop.max(FEWEST_DROPPED) {
            return;
        }
        self.contents.clear();
        self.contents.extend(contents);
        self.contents.sort_unstable();
        let mut out_of_use = std::mem::take(&mut self.out_of_use);
        loop {
            let of_no_use = |at: u32| {
                let stretch = &self.kept[at as usize].stretch;
                match stretch.within {
                    None => self.contents.binary_search(&stretch.left_by).is_err(),
                    Some(around) => self
                        .of(around)
                        .is_none_or(|around| around.stretch.walked_in != stretch.left_by),
                }
            };
            out_of_use.extend(
                (self.at.iter())
                    .filter(|&(_, &at)| of_no_use(at))
                    .map(|(&child, _)| child),
            );
            if out_of_use.is_empty() {
                break;
            }
            // What was inside one of them is found by the next round.
            for child in out_of_use.drain(..) {
                self.forget(child);
            }
        }
        self.out_of_use = out_of_use;
        self.next_drop = 2 * self.kept.len();
        self.at_last_pass = self.kept.len();
    }

    /// Notes that the paint `by` copied the stretch of `child` to `start` of the one around it.
    pub(super) fn copied(&mut self, child: RenderId, start: Place, by: PaintSerial) {
        if let Some(&at) = self.at.get(&child) {
            let stretch = &mut self.kept[at as usize].stretch;
            stretch.start = start;
            stretch.left_by = by;
        }
    }

    /// Drops the stretch of `child`, which the content holds no more or holds twice.
    pub(super) fn forget(&mut self, child: RenderId) {
        if !self.at.is_empty()
            && let Some(at) = self.at.remove(&child)
        {
            self.drop_at(at);
        }
    }

    fn drop_at(&mut self, at: u32) {
        let dropped =
            (self.kept.try_remove(at as usize)).expect("BUG: the index names a stretch kept");
        self.release(dropped.surroundings);
    }

    /// Notes that something below `child` may have changed without a mark that reaches it.
    pub(super) fn unsettle(&mut self, child: RenderId) {
        if !self.at.is_empty()
            && let Some(&at) = self.at.get(&child)
        {
            let surroundings = self.kept[at as usize].surroundings.take();
            self.release(surroundings);
        }
    }

    /// Drops the stretches of the nodes in `removed`, which left the tree.
    pub(super) fn evict(&mut self, removed: &SlotSet<RenderId>) {
        let mut at = std::mem::take(&mut self.at);
        evict_records(&mut at, removed, |_, at| {
            self.drop_at(at);
        });
        self.at = at;
    }

    pub(super) fn clear(&mut self) {
        self.at.clear();
        self.kept = PagedSlab::new();
        self.surroundings = PagedSlab::new();
        self.last = None;
        self.at_last_pass = 0;
    }
}

/// The key of a slab as kept.
fn key(at: usize) -> u32 {
    u32::try_from(at).expect("BUG: an owner holds fewer than 2^32 nodes")
}
