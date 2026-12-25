//! The display lists and effect layers of a slot that are left out of its frames because
//! recording them panicked (ADR-0540).
//!
//! A slot's record keeps its [`PoisonedEntries`] and lends them to the painter for each of the
//! slot's frames, since the painter a panic tore goes and what it panicked on has to stay. The
//! layer walk asks them of each entry it meets ([`PoisonedEntries::admits`]) and notes the one
//! it records, so an unwind says which it was.

use std::sync::{Arc, Weak};

use flui_foundation::RenderId;
use flui_foundation::geometry::canonical_bits_f64;
use flui_layer::{
    BoundaryContent, ContentVersion, Entry, EntryAddress, SceneNodeId, SceneVersion, TrackTime,
};
use rustc_hash::FxHashMap;

use crate::record::cache::{AmbientKey, RasterKey};
use crate::record::ctm::Ctm;

/// How many entries a slot holds. One the scene still has is never dropped for another, so a
/// scene with more broken entries fails its frames, at the price of one painter each.
pub(crate) const MOST_HELD: usize = 256;

/// Where an entry stands in the slot's scene, whatever it holds by now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct EntryPlace {
    pub(crate) node: SceneNodeId,
    /// The render object that painted it.
    pub(crate) owner: RenderId,
    /// Which of its owner's lists, or of its owner's effects, in the node it is.
    pub(crate) ordinal: u32,
    pub(crate) kind: EntryKind,
}

/// What an entry records.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum EntryKind {
    List,
    Effect,
}

impl EntryPlace {
    /// The place of the entry at `at` of `scene`; `None` when it holds neither a list nor an
    /// effect.
    fn of(scene: &SceneVersion, at: EntryAddress) -> Option<Self> {
        let position = usize::try_from(at.entry.get()).ok()?;
        let entry = scene.node(at.node)?.content().entries().get(position)?;
        Self::of_entry(at.node, entry)
    }

    fn of_entry(node: SceneNodeId, entry: &Entry) -> Option<Self> {
        let (owner, ordinal, kind) = match entry {
            Entry::Chunk { chunk, .. } => (chunk.owner(), chunk.ordinal(), EntryKind::List),
            Entry::Effect { owner, ordinal, .. } => (*owner, *ordinal, EntryKind::Effect),
            Entry::Slot { .. } => return None,
        };
        Some(Self {
            node,
            owner,
            ordinal,
            kind,
        })
    }

    /// Whether `scene` has an entry at this place.
    fn is_in(&self, scene: &SceneVersion) -> bool {
        scene.node(self.node).is_some_and(|node| {
            let mut entries = node.content().entries().iter();
            entries.any(|entry| Self::of_entry(self.node, entry) == Some(*self))
        })
    }
}

/// What an entry's recording reads: another value of any of it may record whole.
#[derive(Debug, Clone)]
pub(crate) struct RecordedFrom {
    content: EntryContent,
    transform: EntryTransform,
    ambient: AmbientKey,
    /// Whether a list draws an external texture, whose image is the slot's to change.
    draws_textures: bool,
    /// The time an effect's track was sampled at.
    track_time: Option<TrackTime>,
}

#[derive(Debug, Clone)]
enum EntryContent {
    List(ContentVersion),
    /// An effect layer has no version of its own: the content it stands in, whose next repaint
    /// is another one.
    Effect(Weak<BoundaryContent>),
}

/// The device transform an entry is recorded under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EntryTransform {
    /// Without its whole pixels, which a recording does not read.
    Planar(RasterKey),
    /// One a recording has no key for, in the bits of its matrix.
    Other([u64; 16]),
}

impl EntryTransform {
    fn of(ctm: &Ctm) -> Self {
        match RasterKey::from_ctm(ctm) {
            Some((key, _whole_pixels)) => Self::Planar(key),
            None => Self::Other(ctm.draw().to_cols_array().map(canonical_bits_f64)),
        }
    }
}

impl RecordedFrom {
    /// What the entry at `at` of `scene` is recorded from under `ctm`, `ambient` and
    /// `track_time`; `None` when the address names no list and no effect.
    fn read(
        scene: &SceneVersion,
        at: EntryAddress,
        ctm: &Ctm,
        ambient: AmbientKey,
        track_time: TrackTime,
    ) -> Option<Self> {
        let content = scene.node(at.node)?.content();
        let position = usize::try_from(at.entry.get()).ok()?;
        let (content, draws_textures, track_time) = match content.entries().get(position)? {
            Entry::Chunk { chunk, .. } => {
                let textures = !chunk.textures().is_empty();
                (EntryContent::List(chunk.version()), textures, None)
            }
            Entry::Effect { .. } => {
                let moves = content
                    .effect_layer(at.entry)
                    .is_some_and(|layer| layer.track_settles_at().is_some());
                let content = EntryContent::Effect(Arc::downgrade(content));
                (content, false, moves.then_some(track_time))
            }
            Entry::Slot { .. } => return None,
        };
        Some(Self {
            content,
            transform: EntryTransform::of(ctm),
            ambient,
            draws_textures,
            track_time,
        })
    }
}

impl PartialEq for RecordedFrom {
    fn eq(&self, other: &Self) -> bool {
        let same_content = match (&self.content, &other.content) {
            (EntryContent::List(one), EntryContent::List(two)) => one == two,
            // A `Weak` keeps its allocation, so no other content takes its address.
            (EntryContent::Effect(one), EntryContent::Effect(two)) => Weak::ptr_eq(one, two),
            _ => false,
        };
        same_content
            && self.transform == other.transform
            && self.ambient == other.ambient
            && self.track_time == other.track_time
    }
}

/// What a held entry's recording last panicked on.
#[derive(Debug)]
enum PanickedOn {
    /// What the draw that is made again finds at its place: it is of the same scene.
    ThisFrame,
    /// Read by that draw.
    Read(RecordedFrom),
    /// Never read, since that draw did not come to the entry: tried again.
    Unread,
}

#[derive(Debug)]
struct HeldEntry {
    panicked_on: PanickedOn,
    /// The frame it first waited in for its turn to be tried again.
    waits_since: Option<u64>,
    /// The last frame that came to it.
    met_in: u64,
}

/// What [`PoisonedEntries::poison`] made of an unwind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Poisoned {
    /// An entry the slot did not hold.
    New(EntryPlace),
    /// One it held, which was tried again.
    Again(EntryPlace),
}

/// The entries a slot's frames leave out, and which of them a frame tries again.
#[derive(Debug, Default)]
pub(crate) struct PoisonedEntries {
    held: FxHashMap<EntryPlace, HeldEntry>,
    /// The entry being recorded, which an unwind leaves here.
    recording: Option<EntryAddress>,
    /// Counts the slot's frames; a u64 of them does not wrap.
    frame: u64,
    /// The frame the entries this one tries have waited since; `None` when none waited, and any
    /// is tried.
    turn: Option<u64>,
    /// Whether an entry tried in this frame panicked again: the frame tries no other.
    tried_in_vain: bool,
}

impl PoisonedEntries {
    /// A frame of the slot begins, which may take several draws.
    pub(crate) fn begin_frame(&mut self) {
        let last = self.frame;
        self.frame = last.saturating_add(1);
        self.turn = None;
        self.tried_in_vain = false;
        // One a frame left that failed for more than its panic.
        self.recording = None;
        for held in self.held.values_mut() {
            if matches!(held.panicked_on, PanickedOn::ThisFrame) {
                held.panicked_on = PanickedOn::Unread;
            }
            // One the frame before did not come to is not on the screen, and holds up no other.
            if held.met_in != last {
                held.waits_since = None;
            }
            self.turn = match (self.turn, held.waits_since) {
                (Some(turn), Some(since)) => Some(turn.min(since)),
                (turn, since) => turn.or(since),
            };
        }
    }

    /// Whether the entry at `at` of `scene` is recorded, met under `ctm`, `ambient` and
    /// `track_time`. One held is left out while it is recorded from what it panicked on. Once
    /// that has changed it is due, and tried in its turn: the entries that waited longest go
    /// first, and a frame tries none after one that panicked again.
    pub(crate) fn admits(
        &mut self,
        scene: &SceneVersion,
        at: EntryAddress,
        ctm: impl FnOnce() -> Ctm,
        ambient: AmbientKey,
        track_time: TrackTime,
    ) -> bool {
        if self.held.is_empty() {
            return true;
        }
        let Some(held) = EntryPlace::of(scene, at).and_then(|place| self.held.get_mut(&place))
        else {
            return true;
        };
        let Some(now) = RecordedFrom::read(scene, at, &ctm(), ambient, track_time) else {
            return true;
        };
        held.met_in = self.frame;
        match &held.panicked_on {
            PanickedOn::ThisFrame => {
                held.panicked_on = PanickedOn::Read(now);
                false
            }
            PanickedOn::Read(before) if *before == now => {
                held.waits_since = None;
                false
            }
            PanickedOn::Read(_) | PanickedOn::Unread => {
                let has_the_turn = self.turn.is_none() || held.waits_since == self.turn;
                let tried = has_the_turn && !self.tried_in_vain;
                if !tried {
                    held.waits_since.get_or_insert(self.frame);
                }
                tried
            }
        }
    }

    /// The recording of the entry at `at` begins.
    pub(crate) fn begin(&mut self, at: EntryAddress) {
        self.recording = Some(at);
    }

    /// The recording [`Self::begin`] noted ended without a panic, so the entry is held no more.
    pub(crate) fn end(&mut self, scene: &SceneVersion) {
        let recorded = self.recording.take();
        if !self.held.is_empty()
            && let Some(place) = recorded.and_then(|at| EntryPlace::of(scene, at))
        {
            self.held.remove(&place);
        }
    }

    /// Holds the entry a draw of `scene` unwound in, for the next draw to leave out. `None` when
    /// the draw unwound in no entry, or there is no room for one more.
    ///
    /// A frame draws again after each answer but `None`, and each holds one entry more or is the
    /// one entry tried in vain, so a frame takes at most [`MOST_HELD`] draws and two.
    pub(crate) fn poison(&mut self, scene: &SceneVersion) -> Option<Poisoned> {
        let place = EntryPlace::of(scene, self.recording.take()?)?;
        if let Some(held) = self.held.get_mut(&place) {
            held.panicked_on = PanickedOn::ThisFrame;
            held.waits_since = None;
            self.tried_in_vain = true;
            return Some(Poisoned::Again(place));
        }
        if self.held.len() >= MOST_HELD {
            self.held.retain(|place, _| place.is_in(scene));
        }
        if self.held.len() >= MOST_HELD {
            return None;
        }
        self.held.insert(
            place,
            HeldEntry {
                panicked_on: PanickedOn::ThisFrame,
                waits_since: None,
                met_in: self.frame,
            },
        );
        Some(Poisoned::New(place))
    }

    /// Whether the frame came to an entry that waits for its turn: the slot's next frame tries
    /// one at least.
    pub(crate) fn waits(&self) -> bool {
        (self.held.values()).any(|held| held.waits_since.is_some() && held.met_in == self.frame)
    }

    /// The slot's external textures changed: the lists that draw one are recorded
    /// from something else than they panicked on.
    pub(crate) fn textures_changed(&mut self) {
        for held in self.held.values_mut() {
            if matches!(&held.panicked_on, PanickedOn::Read(from) if from.draws_textures) {
                held.panicked_on = PanickedOn::Unread;
            }
        }
    }

    /// The slot is drawn on another device from now on: what panicked may have been a limit of
    /// the one it leaves.
    pub(crate) fn leave_device(&mut self) {
        self.held.clear();
        self.recording = None;
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.held.len()
    }
}
