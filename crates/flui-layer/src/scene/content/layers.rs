//! The layers of a content's effects, and what they put into its indexes.
//!
//! A composited-layer update replaces one layer of a content and keeps the
//! rest. The layers of a content of many effects therefore stand in blocks
//! that contents share: an update copies the block it writes into, and a
//! reader that looks for what changed steps over the blocks both contents
//! hold. The lists of the effects a version looks up by kind are shared
//! whole while no replaced layer is listed otherwise.

use std::sync::Arc;

use flui_foundation::PopupId;

use super::super::geometry::Scope;
use super::{EffectScope, EntryIndex, LinkRole};
use crate::damage::closure::FilterReads;
use crate::layer::{EffectLayer, Layer};
use crate::link::LayerLink;
use crate::track::TrackTime;

/// How many layers a block holds. A content of as many effects or fewer keeps
/// them in a vector of its own, which an update copies whole.
const LAYERS: usize = 16;

/// An effect's layer with what the effect and everything under it draw.
#[derive(Debug, Clone)]
pub(super) struct DrawnEffect {
    effect: EffectLayer,
    /// In the space that holds the effect ([`Scope::out_of`]). `None` where
    /// its content alone cannot say: a child boundary or a follower in its
    /// scope draws what its version makes of it.
    draws: Option<Scope>,
}

type Block = Arc<Vec<DrawnEffect>>;

/// One layer per effect of a content, in paint order.
#[derive(Debug, Default)]
pub(super) struct Layers {
    /// Every layer, while they are [`LAYERS`] or fewer.
    few: Vec<DrawnEffect>,
    /// Every layer otherwise, each block but the last full.
    blocks: Vec<Block>,
    /// Emptied blocks nothing else holds, for the next one written.
    spare: Vec<Block>,
}

impl Layers {
    pub(super) fn len(&self) -> usize {
        self.blocks.last().map_or(self.few.len(), |last| {
            (self.blocks.len() - 1) * LAYERS + last.len()
        })
    }

    fn get(&self, position: usize) -> &DrawnEffect {
        match self.blocks.get(position / LAYERS) {
            Some(block) => &block[position % LAYERS],
            None => &self.few[position],
        }
    }

    /// The effect at `position` among the effects.
    pub(super) fn effect(&self, position: usize) -> &EffectLayer {
        &self.get(position).effect
    }

    /// The layer of the effect at `position` among the effects.
    pub(super) fn layer(&self, position: usize) -> &Layer {
        self.get(position).effect.as_layer()
    }

    /// What the effect at `position` draws ([`DrawnEffect::draws`]).
    pub(super) fn draws(&self, position: usize) -> Option<Scope> {
        self.get(position).draws
    }

    pub(super) fn set_draws(&mut self, position: usize, draws: Option<Scope>) {
        self.get_mut(position).draws = draws;
    }

    /// Puts `effect` in place of the one at `position`. The layer it replaces
    /// drops here unless another content holds its block.
    pub(super) fn replace(&mut self, position: usize, effect: EffectLayer) {
        self.get_mut(position).effect = effect;
    }

    /// The layer at `position` to write to, its block copied first where
    /// another content holds it too.
    fn get_mut(&mut self, position: usize) -> &mut DrawnEffect {
        if self.blocks.is_empty() {
            return &mut self.few[position];
        }
        &mut self.own(position / LAYERS)[position % LAYERS]
    }

    /// The block at `at`, copied where another content holds it.
    fn own(&mut self, at: usize) -> &mut Vec<DrawnEffect> {
        let Self { blocks, spare, .. } = self;
        let block = &mut blocks[at];
        if Arc::get_mut(block).is_none() {
            let mut copy = fresh(spare);
            held_alone(&mut copy).extend_from_slice(block);
            *block = copy;
        }
        held_alone(block)
    }

    /// Adds the layer of the next effect, what it draws not read yet.
    pub(super) fn push(&mut self, effect: EffectLayer) {
        let len = self.len();
        if len == LAYERS && self.blocks.is_empty() {
            // Its room stays with `few`: the next content built in this room starts there.
            let mut first = fresh(&mut self.spare);
            held_alone(&mut first).append(&mut self.few);
            self.blocks.push(first);
        }
        let into = if len < LAYERS {
            &mut self.few
        } else {
            if len.is_multiple_of(LAYERS) {
                let block = fresh(&mut self.spare);
                self.blocks.push(block);
            }
            self.own(len / LAYERS)
        };
        into.push(DrawnEffect {
            effect,
            draws: None,
        });
    }

    /// Drops every layer from `len` on, handing `dropped` each effect that
    /// would otherwise be dropped here (not shared with another content).
    pub(super) fn truncate_handing(&mut self, len: usize, mut dropped: impl FnMut(EffectLayer)) {
        if self.blocks.is_empty() {
            for drawn in self.few.drain(len..) {
                dropped(drawn.effect);
            }
            return;
        }
        if len <= LAYERS {
            self.few.extend_from_slice(&self.blocks[0][..len]);
            for (index, mut block) in self.blocks.drain(..).enumerate() {
                if let Some(held) = Arc::get_mut(&mut block) {
                    if index == 0 {
                        for drawn in held.drain(len..) {
                            dropped(drawn.effect);
                        }
                        held.clear();
                    } else {
                        for drawn in held.drain(..) {
                            dropped(drawn.effect);
                        }
                    }
                    self.spare.push(block);
                }
            }
            return;
        }
        let first_dropped = len.div_ceil(LAYERS);
        for mut block in self.blocks.drain(first_dropped..) {
            if let Some(held) = Arc::get_mut(&mut block) {
                for drawn in held.drain(..) {
                    dropped(drawn.effect);
                }
                self.spare.push(block);
            }
        }
        let keep = (len - 1) % LAYERS + 1;
        for drawn in self.own(first_dropped - 1).drain(keep..) {
            dropped(drawn.effect);
        }
    }

    /// Becomes the layers of `base`, in the room this one, emptied, holds.
    pub(super) fn copy_from(&mut self, base: &Self) {
        self.few.clone_from(&base.few);
        self.blocks.clone_from(&base.blocks);
        // The block a copy writes into comes back to it emptied ([`Self::clear`]): the
        // room is asked for with the rest, not by the frame that lets go of it.
        if !base.blocks.is_empty() && self.spare.capacity() == 0 {
            self.spare.reserve_exact(1);
        }
    }

    /// The positions at which a layer of `other`, those of a content of the same
    /// stream, has another effect, ascending. It reads the blocks the two do not
    /// share.
    pub(super) fn changed<'l>(&'l self, other: &'l Self) -> impl Iterator<Item = usize> + 'l {
        let few = (0, &self.few[..], &other.few[..]);
        let blocks = (self.blocks.iter().zip(&other.blocks).enumerate())
            .filter(|(_, (one, other))| !Arc::ptr_eq(one, other))
            .map(|(at, (one, other))| (at * LAYERS, &one[..], &other[..]));
        std::iter::once(few)
            .chain(blocks)
            .flat_map(|(start, one, other)| {
                (one.iter().zip(other).enumerate())
                    .filter(|(_, (one, other))| {
                        !one.effect.as_layer().same_effect(other.effect.as_layer())
                    })
                    .map(move |(at, _)| start + at)
            })
    }

    /// Lets go of every layer, keeping the vectors' room and the blocks nothing else
    /// holds, while all of it is at most `most`. The layers drop here.
    pub(super) fn clear(&mut self, most: usize) {
        self.few.clear();
        self.let_go(0, most);
    }

    /// Lets go of the blocks from the one at `from` on, keeping those nothing else holds
    /// for the next ones written, while all the room kept is at most `most`.
    fn let_go(&mut self, from: usize, most: usize) {
        // Counted here, not by the caller: another thread can let go of a block at any
        // moment, and it is then held alone.
        let mut room = self.room() + self.blocks.capacity();
        for mut block in self.blocks.drain(from..) {
            if let Some(held) = Arc::get_mut(&mut block)
                && room + held.capacity() <= most
            {
                held.clear();
                room += held.capacity();
                self.spare.push(block);
            }
        }
    }

    /// The layers it holds room for once emptied.
    pub(super) fn room(&self) -> usize {
        self.few.capacity()
            + self
                .spare
                .iter()
                .map(|block| block.capacity())
                .sum::<usize>()
    }

    /// The room it holds once emptied by [`Self::clear`], before that, the vector of
    /// blocks among it.
    pub(super) fn room_once_clear(&self) -> usize {
        let own = |block: &Block| match Arc::strong_count(block) {
            1 => block.capacity(),
            _ => 0,
        };
        self.room() + self.blocks.capacity() + self.blocks.iter().map(own).sum::<usize>()
    }

    /// The room left over once these emptied layers become a copy of `other` with
    /// one written to; `None` where that would ask the heap for more.
    pub(super) fn room_beyond(&self, other: &Self) -> Option<usize> {
        if other.blocks.is_empty() {
            return self.room().checked_sub(other.few.len()).filter(|_| {
                // A spare block holds no short content's layers.
                self.few.capacity() >= other.few.len()
            });
        }
        let blocks = self.blocks.capacity().checked_sub(other.blocks.len())?;
        (self.room().checked_sub(LAYERS))
            .filter(|_| !self.spare.is_empty())
            .map(|room| room + blocks)
    }

    /// Emptied layers with room for a copy of these.
    pub(super) fn blank(&self) -> Self {
        Self {
            few: Vec::with_capacity(self.few.len()),
            blocks: Vec::with_capacity(self.blocks.len()),
            spare: Vec::new(),
        }
    }
}

/// An emptied block to write into: a spare one, or a new one with its room.
fn fresh(spare: &mut Vec<Block>) -> Block {
    spare
        .pop()
        .unwrap_or_else(|| Arc::new(Vec::with_capacity(LAYERS)))
}

/// `block`, which no other content holds.
fn held_alone(block: &mut Block) -> &mut Vec<DrawnEffect> {
    Arc::get_mut(block).expect("BUG: a block written to is held by one content alone")
}

/// What one layer puts into the lists of its content.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Listing {
    link: Option<(LayerLink, LinkRole)>,
    popup: Option<PopupId>,
    over_popups: bool,
    annotated: bool,
    settles: Option<TrackTime>,
    closure: bool,
}

impl Listing {
    const NONE: Self = Self {
        link: None,
        popup: None,
        over_popups: false,
        annotated: false,
        settles: None,
        closure: false,
    };

    pub(super) fn of(layer: &Layer) -> Self {
        let mut listing = Self {
            settles: layer.track_settles_at(),
            closure: layer_has_closure(layer),
            ..Self::NONE
        };
        match layer {
            Layer::Leader(leader) => listing.link = Some((leader.link(), LinkRole::Leader)),
            Layer::Follower(follower) => {
                listing.link = Some((follower.link(), LinkRole::Follower));
            }
            Layer::Popup(popup) => listing.popup = Some(popup.id()),
            Layer::OverPopups(_) => listing.over_popups = true,
            Layer::AnnotatedRegion(_) => listing.annotated = true,
            _ => {}
        }
        listing
    }
}

/// The effects of a content a version looks up by kind. A content that lists
/// none holds none ([`LayerLists::NONE`]).
#[derive(Debug)]
pub(super) struct LayerLists {
    /// Each link layer, in paint order.
    pub(super) links: Vec<(LayerLink, LinkRole, EntryIndex)>,
    /// Each popup layer, by popup, in paint order.
    pub(super) popups: Vec<(PopupId, EntryIndex)>,
    /// Each layer drawn over the popups too, in paint order.
    pub(super) over_popups: Vec<EntryIndex>,
    /// Each effect that reads pixels other than those it draws, in paint
    /// order.
    pub(super) closures: Vec<EntryIndex>,
    /// Each effect that follows a track, in paint order.
    pub(super) tracked: Vec<EntryIndex>,
    /// Each annotated region, in paint order.
    pub(super) annotated: Vec<EntryIndex>,
    /// The last time a track of the content settles at, `None` when it states none
    /// (ADR-0439 §4).
    pub(super) tracks_settle: Option<TrackTime>,
}

impl LayerLists {
    /// The lists of a content that lists no effect.
    pub(super) const NONE: Self = Self {
        links: Vec::new(),
        popups: Vec::new(),
        over_popups: Vec::new(),
        closures: Vec::new(),
        tracked: Vec::new(),
        annotated: Vec::new(),
        tracks_settle: None,
    };

    /// The lists of `layers`, the effects of `scopes`, written into `held` where
    /// nothing else holds it; `None` where none is listed.
    pub(super) fn of(
        held: Option<Arc<Self>>,
        scopes: &[EffectScope],
        layers: &Layers,
    ) -> Option<Arc<Self>> {
        let mut room = held.filter(|held| Arc::strong_count(held) == 1);
        let mut lists = None;
        for (at, scope) in scopes.iter().enumerate() {
            let listing = Listing::of(layers.layer(at));
            if listing == Listing::NONE {
                continue;
            }
            let lists = lists.get_or_insert_with(|| {
                let mut lists = room.take().unwrap_or_else(|| Arc::new(Self::NONE));
                Arc::get_mut(&mut lists)
                    .expect("BUG: lists being written are held by one content alone")
                    .clear();
                lists
            });
            Arc::get_mut(lists)
                .expect("BUG: lists being written are held by one content alone")
                .add(scope.entry, listing);
        }
        lists
    }

    fn add(&mut self, entry: EntryIndex, listing: Listing) {
        let Listing {
            link,
            popup,
            over_popups,
            annotated,
            settles,
            closure,
        } = listing;
        self.links
            .extend(link.map(|(link, role)| (link, role, entry)));
        self.popups.extend(popup.map(|popup| (popup, entry)));
        self.over_popups.extend(over_popups.then_some(entry));
        self.annotated.extend(annotated.then_some(entry));
        self.tracked.extend(settles.map(|_| entry));
        self.tracks_settle = self.tracks_settle.max(settles);
        self.closures.extend(closure.then_some(entry));
    }

    /// Lets go of every entry, keeping the vectors' room.
    pub(super) fn clear(&mut self) {
        self.links.clear();
        self.popups.clear();
        self.over_popups.clear();
        self.closures.clear();
        self.tracked.clear();
        self.annotated.clear();
        self.tracks_settle = None;
    }

    /// The room its vectors hold, summed.
    pub(super) fn room(&self) -> usize {
        self.links.capacity()
            + self.popups.capacity()
            + self.over_popups.capacity()
            + self.closures.capacity()
            + self.tracked.capacity()
            + self.annotated.capacity()
    }
}

/// Whether an effect of `layer` reads pixels other than those it draws, so
/// damage that meets it takes its read closure (ADR-0304 §6). A colour filter
/// and an image filter of colour stages make each pixel from the one under it.
fn layer_has_closure(layer: &Layer) -> bool {
    match layer {
        Layer::BackdropFilter(_) => true,
        Layer::ImageFilter(filter) => FilterReads::of(filter.filter()) != FilterReads::ItsOwn,
        _ => false,
    }
}
