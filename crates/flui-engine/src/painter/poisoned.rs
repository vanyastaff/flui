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
    TransformMotion,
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
        let entry = scene
            .node(at.node)?
            .content()
            .entries()
            .get(at.entry.get())?;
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

/// The state of the painter an entry is recorded under.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RecordedUnder {
    pub(crate) ctm: Ctm,
    pub(crate) ambient: AmbientKey,
    /// Whether the clip in force leaves parts of pixels, by which a stroke is recorded.
    pub(crate) is_cut: bool,
    /// The time the scene's tracks are sampled at.
    pub(crate) track_time: TrackTime,
}

/// What an entry's recording reads: another value of any of it may record whole.
#[derive(Debug, Clone)]
pub(crate) struct RecordedFrom {
    content: EntryContent,
    transform: EntryTransform,
    ambient: AmbientKey,
    is_cut: bool,
    /// The time an effect's track was sampled at.
    track_time: Option<TrackTime>,
    /// Whether a list draws an external texture, whose image is the slot's to change.
    draws_textures: bool,
}

#[derive(Debug, Clone)]
enum EntryContent {
    List(ContentVersion),
    /// An effect layer has no version of its own: the content it stands in, whose next repaint
    /// is another one.
    Effect(Weak<BoundaryContent>),
}

/// The device transform an entry is recorded under, and for a follower the one its leader gives
/// it with that: the leader may stand in another boundary, whose repaint leaves the follower's
/// content as it is.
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
    /// What the entry at `at` of `scene` is recorded from `under` that state; `None` when the
    /// address names no list and no effect.
    fn read(scene: &SceneVersion, at: EntryAddress, under: &RecordedUnder) -> Option<Self> {
        let content = scene.node(at.node)?.content();
        let mut ctm = under.ctm;
        let (content, draws_textures, track_time) = match content.entries().get(at.entry.get())? {
            Entry::Chunk { chunk, .. } => {
                let textures = !chunk.textures().is_empty();
                (EntryContent::List(chunk.version()), textures, None)
            }
            Entry::Effect { .. } => {
                // A track that rests moves the effect no more, whatever the time.
                let track_time = content
                    .effect_layer(at.entry)
                    .and_then(flui_layer::Layer::track_settles_at)
                    .map(|settles| under.track_time.min(settles));
                if let Some(led) = scene.follower_transform(at) {
                    ctm.concat(
                        &glam::DMat4::from_cols_array(&led.m),
                        TransformMotion::AtRest,
                    );
                }
                let content = EntryContent::Effect(Arc::downgrade(content));
                (content, false, track_time)
            }
            Entry::Slot { .. } => return None,
        };
        Some(Self {
            content,
            transform: EntryTransform::of(&ctm),
            ambient: under.ambient,
            is_cut: under.is_cut,
            track_time,
            draws_textures,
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
            && self.is_cut == other.is_cut
            && self.track_time == other.track_time
    }
}

/// What a held entry's recording last panicked on.
#[derive(Debug)]
enum PanickedOn {
    /// What the draw that is made again finds at its place: it is of the same scene.
    ThisFrame,
    /// Read by that draw.
    Read(Box<RecordedFrom>),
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
pub(crate) enum PoisonOutcome {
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
    /// Whether an entry that was left out is drawn in this frame.
    drawn_again: bool,
}

impl PoisonedEntries {
    /// A frame of the slot begins, which may take several draws.
    pub(crate) fn begin_frame(&mut self) {
        // The last frame that came to a held entry. One that was hidden, or refused before its
        // walk, came to none and takes no entry's turn.
        let last = self.held.values().map(|held| held.met_in).max();
        self.frame = self.frame.saturating_add(1);
        self.turn = None;
        self.tried_in_vain = false;
        self.drawn_again = false;
        // One a frame left that failed for more than its panic.
        self.recording = None;
        for held in self.held.values_mut() {
            if matches!(held.panicked_on, PanickedOn::ThisFrame) {
                held.panicked_on = PanickedOn::Unread;
            }
            // One that frame did not come to is not on the screen, and holds up no other.
            if Some(held.met_in) != last {
                held.waits_since = None;
            }
            self.turn = match (self.turn, held.waits_since) {
                (Some(turn), Some(since)) => Some(turn.min(since)),
                (turn, since) => turn.or(since),
            };
        }
    }

    /// Whether the entry at `at` of `scene`, met `under` a state of the painter, is recorded. One
    /// held is left out while it is recorded from what it panicked on. Once that has changed it is
    /// due, and tried in its turn: the entries that waited longest go first, and a frame tries
    /// none after one that panicked again. `under` is asked only for one held.
    pub(crate) fn admits(
        &mut self,
        scene: &SceneVersion,
        at: EntryAddress,
        under: impl FnOnce() -> RecordedUnder,
    ) -> bool {
        if self.held.is_empty() {
            return true;
        }
        let Some(held) = EntryPlace::of(scene, at).and_then(|place| self.held.get_mut(&place))
        else {
            return true;
        };
        let Some(now) = RecordedFrom::read(scene, at, &under()) else {
            return true;
        };
        held.met_in = self.frame;
        match &held.panicked_on {
            PanickedOn::ThisFrame => {
                held.panicked_on = PanickedOn::Read(Box::new(now));
                false
            }
            PanickedOn::Read(before) if **before == now => {
                held.waits_since = None;
                false
            }
            PanickedOn::Read(_) | PanickedOn::Unread => {
                // Neither says a frame where none waited for this one.
                let has_the_turn = held.waits_since == self.turn;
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
            self.drawn_again |= self.held.remove(&place).is_some();
        }
    }

    /// Holds the entry a draw of `scene` unwound in, for the next draw to leave out. `None` when
    /// the draw unwound in no entry, or there is no room for one more.
    ///
    /// A frame draws again after each answer but `None`, and each holds one entry more or is the
    /// one entry tried in vain, so a frame takes at most [`MOST_HELD`] draws and two.
    pub(crate) fn poison(&mut self, scene: &SceneVersion) -> Option<PoisonOutcome> {
        let place = EntryPlace::of(scene, self.recording.take()?)?;
        if let Some(held) = self.held.get_mut(&place) {
            held.panicked_on = PanickedOn::ThisFrame;
            held.waits_since = None;
            self.tried_in_vain = true;
            return Some(PoisonOutcome::Again(place));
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
        Some(PoisonOutcome::New(place))
    }

    /// Whether the image a frame drew lacks an entry the next full frame of the same scene may
    /// draw. One waits for its turn, of which that frame tries one at least; or, in a frame that
    /// `was_partial`, one is drawn again, whose pixels the frame's region may hold a part of.
    pub(crate) fn owes_a_frame(&self, was_partial: bool) -> bool {
        (was_partial && self.drawn_again) || self.waits()
    }

    /// Whether the frame came to an entry that waits for its turn.
    fn waits(&self) -> bool {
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
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.held.len()
    }
}

#[cfg(test)]
mod tests {
    use flui_foundation::SurfaceGeneration;
    use flui_layer::{Chunk, SceneOp, SceneOwner, SurfaceKey};

    use super::*;

    const UNDER: RecordedUnder = RecordedUnder {
        ctm: Ctm::IDENTITY,
        ambient: AmbientKey::new((64, 64), false),
        is_cut: false,
        track_time: TrackTime::REST,
    };
    const SURFACE: SurfaceKey = SurfaceKey::new((64, 64), SurfaceGeneration::ZERO);

    /// A scene of one list for each owner, each of a version of its own.
    fn lists(
        owner: &mut SceneOwner,
        owners: std::ops::Range<usize>,
    ) -> (SceneVersion, Vec<EntryAddress>) {
        let mut writer = owner.writer();
        let node = writer.current().root();
        let mut content = BoundaryContent::builder();
        let mut at = Vec::new();
        for number in owners {
            let version = writer.next_content_version().expect("a content version");
            let list = flui_painting::Canvas::new().finish();
            let chunk = Chunk::new(RenderId::new(number + 1), 0, version, list);
            let entry = content.chunk(Arc::new(chunk));
            at.push(EntryAddress { node, entry });
        }
        writer.push(SceneOp::Publish {
            node,
            content: Arc::new(content.finish()),
        });
        owner.apply(SURFACE).expect("the scene applies");
        (owner.current().clone(), at)
    }

    /// Draws `scene` as a slot's frame whose recording panics at each list, and answers how many
    /// draws the frame took; `None` for one that failed.
    fn frame(
        entries: &mut PoisonedEntries,
        (scene, lists): &(SceneVersion, Vec<EntryAddress>),
    ) -> Option<usize> {
        entries.begin_frame();
        for draws in 1.. {
            let recorded = lists
                .iter()
                .find(|at| entries.admits(scene, **at, || UNDER));
            let Some(at) = recorded else {
                return Some(draws);
            };
            entries.begin(*at);
            entries.poison(scene)?;
        }
        unreachable!("BUG: a frame draws again until it ends")
    }

    /// Draws `scene` as a slot's frame that comes to the entry at `at` alone, whose recording panics,
    /// and answers whether it was recorded; once, since the frame that is drawn again leaves it out.
    fn is_tried_once(
        entries: &mut PoisonedEntries,
        scene: &SceneVersion,
        at: EntryAddress,
        under: RecordedUnder,
    ) -> bool {
        entries.begin_frame();
        let mut is_tried = false;
        while entries.admits(scene, at, || under) {
            entries.begin(at);
            entries.poison(scene).expect("there is room");
            assert!(!is_tried, "a frame records an entry that panics once");
            is_tried = true;
        }
        is_tried
    }

    /// A list is recorded for the size of its target, for whether its text takes the stripes of the
    /// display and by whether the clip above it leaves parts of pixels, so another of any tries it
    /// again. The time is nothing to a list.
    ///
    /// Red-check: leave the ambient key or the clip out of `RecordedFrom`'s
    /// comparison and its rows are not tried; keep the time of a list and the last
    /// row is.
    /// ```diff
    /// src/painter/poisoned.rs
    /// -            && self.ambient == other.ambient
    /// ```
    /// ```diff
    /// src/painter/poisoned.rs
    /// -            && self.is_cut == other.is_cut
    /// ```
    /// ```diff
    /// src/painter/poisoned.rs
    /// -                (EntryContent::List(chunk.version()), textures, None)
    /// +                (EntryContent::List(chunk.version()), textures, Some(under.track_time))
    /// ```
    #[test]
    fn a_held_list_is_tried_under_another_target_or_clip() {
        let mut owner = SceneOwner::new();
        let (scene, at) = lists(&mut owner, 0..1);
        let ambient = |size, stripes| RecordedUnder {
            ambient: AmbientKey::new(size, stripes),
            ..UNDER
        };
        let cut = RecordedUnder {
            is_cut: true,
            ..UNDER
        };
        let later = RecordedUnder {
            track_time: TrackTime::from_nanos(1),
            ..UNDER
        };
        for (name, under, is_tried) in [
            ("the same", UNDER, false),
            ("another size", ambient((64, 65), false), true),
            ("stripes", ambient((64, 64), true), true),
            ("a clip that cuts pixels", cut, true),
            ("a later time", later, false),
        ] {
            let mut entries = PoisonedEntries::default();
            let mut is_recorded = |under| is_tried_once(&mut entries, &scene, at[0], under);
            assert!(is_recorded(UNDER), "{name}: precondition");
            assert_eq!(is_recorded(under), is_tried, "{name}");
        }
    }

    /// A follower is recorded where its leader puts it, which another boundary may move while the
    /// follower's own content stays as it is. As for a list, a move by whole pixels is none.
    ///
    /// Red-check: leave the leader's transform out of `RecordedFrom` and the follower
    /// stays out once its leader moved by a part of a pixel.
    /// ```diff
    /// src/painter/poisoned.rs
    /// -                if let Some(led) = scene.follower_transform(at) {
    /// +                if let Some(led) = scene.follower_transform(at).filter(|_| false) {
    /// ```
    /// Compare the matrix as it is, and it is tried after a move by whole pixels.
    /// ```diff
    /// src/painter/poisoned.rs
    /// -        match RasterKey::from_ctm(ctm) {
    /// +        match RasterKey::from_ctm(ctm).filter(|_| false) {
    /// ```
    #[test]
    fn a_held_follower_is_tried_when_its_leader_moved() {
        use flui_foundation::geometry::{Offset, Size};
        use flui_layer::{FollowerLayer, LayerLink, LeaderLayer, Placement};

        let link = LayerLink::new();
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let (node, leads) = (writer.current().root(), writer.mint_node());
        let mut content = BoundaryContent::builder();
        content.push_effect(
            LeaderLayer::new(link, Size::new(8.0, 8.0)),
            RenderId::new(1),
            0,
        );
        content.pop_effect().expect("the effect just pushed");
        writer.push(SceneOp::Publish {
            node: leads,
            content: Arc::new(content.finish()),
        });
        let mut content = BoundaryContent::builder();
        content.slot(leads);
        content.push_effect(FollowerLayer::new(link), RenderId::new(2), 0);
        let entry = content.pop_effect().expect("the effect just pushed");
        let at = EntryAddress { node, entry };
        writer.push(SceneOp::Publish {
            node,
            content: Arc::new(content.finish()),
        });
        owner.apply(SURFACE).expect("the scene applies");
        let scene = owner.current().clone();
        assert!(scene.follower_transform(at).is_some(), "it is led");
        let mut entries = PoisonedEntries::default();
        assert!(is_tried_once(&mut entries, &scene, at, UNDER));
        assert!(!is_tried_once(&mut entries, &scene, at, UNDER));

        for (to, is_tried) in [(5.0, false), (5.5, true), (9.5, false)] {
            let placement = Placement::try_new(Offset::new(to, 0.0)).expect("a finite placement");
            owner.writer().push(SceneOp::Place {
                node: leads,
                placement,
            });
            owner.apply(SURFACE).expect("the scene applies");
            let tried = is_tried_once(&mut entries, owner.current(), at, UNDER);
            assert_eq!(tried, is_tried, "led to {to}");
            assert!(!is_tried_once(&mut entries, owner.current(), at, UNDER));
        }
    }

    /// An effect layer is recorded from the content it stands in, which has no version for one
    /// layer, and, while its track moves, from the time. At rest the time is nothing to it, nor to
    /// a layer without a track.
    ///
    /// Red-check: leave the track's time out of `RecordedFrom` and the second row is
    /// not tried.
    /// ```diff
    /// src/painter/poisoned.rs
    /// -            && self.track_time == other.track_time
    /// ```
    /// Take the time as it is, and the third row is tried.
    /// ```diff
    /// src/painter/poisoned.rs
    /// -                    .map(|settles| under.track_time.min(settles));
    /// +                    .map(|_| under.track_time);
    /// ```
    #[test]
    fn a_held_effect_is_tried_when_its_track_moved_it() {
        use flui_foundation::geometry::Offset;
        use flui_layer::{CubicBezier, CubicBezierTrack, EffectLayer, MotionTrack, OpacityLayer};

        const START: TrackTime = TrackTime::from_nanos(5_000_000);
        let sampled = |track_time| RecordedUnder {
            track_time,
            ..UNDER
        };
        let after = |millis| START.saturating_add(std::time::Duration::from_millis(millis));
        let whole = std::time::Duration::from_millis(100);
        let track = CubicBezierTrack::try_new(CubicBezier::EASE_IN_OUT, START, whole, 0.0, 1.0);
        let moving = OpacityLayer::tracked(
            Into::<MotionTrack>::into(track.expect("a curve track")),
            Offset::ZERO,
        );
        let still = OpacityLayer::new(0.5);
        for (name, layer, then, now, is_tried) in [
            ("the same time", &moving, after(10), after(10), false),
            ("a later time", &moving, after(10), after(20), true),
            (
                "a later time at rest",
                &moving,
                after(100),
                after(200),
                false,
            ),
            (
                "a layer without a track",
                &still,
                after(10),
                after(20),
                false,
            ),
        ] {
            let mut owner = SceneOwner::new();
            let mut writer = owner.writer();
            let node = writer.current().root();
            let mut content = BoundaryContent::builder();
            content.push_effect(EffectLayer::from(layer.clone()), RenderId::new(1), 0);
            let entry = content.pop_effect().expect("the effect just pushed");
            let at = EntryAddress { node, entry };
            writer.push(SceneOp::Publish {
                node,
                content: Arc::new(content.finish()),
            });
            owner.apply(SURFACE).expect("the scene applies");
            let scene = owner.current().clone();

            let mut entries = PoisonedEntries::default();
            let mut is_recorded =
                |scene: &SceneVersion, time| is_tried_once(&mut entries, scene, at, sampled(time));
            assert!(is_recorded(&scene, then), "{name}: precondition");
            assert_eq!(is_recorded(&scene, now), is_tried, "{name}");

            let mut writer = owner.writer();
            let content = scene.node(node).expect("the root").content();
            let content = writer
                .with_effects(content, [])
                .expect("no index to refuse");
            writer.push(SceneOp::Publish { node, content });
            owner.apply(SURFACE).expect("the scene applies");
            let repainted = owner.current().clone();
            assert!(is_recorded(&repainted, now), "{name}: another content");
        }
    }

    /// An entry that waits for its turn and is no longer met, scrolled off the screen, holds up no
    /// other: the frame after tries the one that is met.
    ///
    /// Red-check: keep `waits_since` of an entry the frame before did not meet and
    /// the last frame tries nothing.
    /// ```diff
    /// src/painter/poisoned.rs
    /// -            if Some(held.met_in) != last {
    /// +            if false && Some(held.met_in) != last {
    /// ```
    #[test]
    fn an_entry_no_frame_comes_to_holds_up_no_other() {
        let mut owner = SceneOwner::new();
        let mut entries = PoisonedEntries::default();
        let broken = lists(&mut owner, 0..3);
        assert_eq!(frame(&mut entries, &broken), Some(4));
        assert!(!entries.owes_a_frame(false));
        let repainted = lists(&mut owner, 0..3);
        assert_eq!(frame(&mut entries, &repainted), Some(2));
        assert!(entries.owes_a_frame(false), "the second and the third");

        let first_alone = lists(&mut owner, 0..1);
        assert_eq!(frame(&mut entries, &first_alone), Some(1), "not its turn");
        assert!(entries.owes_a_frame(false));
        assert_eq!(frame(&mut entries, &first_alone), Some(2));
        assert!(!entries.owes_a_frame(false));
    }

    /// An entry whose repeated draw ended before it came to it, by a panic of the frame's own say,
    /// was read by none: the next frame tries it, though the scene is the same.
    ///
    /// Red-check: leave `ThisFrame` as it is in `begin_frame` and the next frame takes
    /// what it meets for what the entry panicked on.
    /// ```diff
    /// src/painter/poisoned.rs
    /// -            if matches!(held.panicked_on, PanickedOn::ThisFrame) {
    /// +            if false && matches!(held.panicked_on, PanickedOn::ThisFrame) {
    /// ```
    #[test]
    fn an_entry_the_repeated_draw_did_not_come_to_is_tried_again() {
        let mut owner = SceneOwner::new();
        let mut entries = PoisonedEntries::default();
        let (scene, at) = lists(&mut owner, 0..1);
        entries.begin_frame();
        assert!(entries.admits(&scene, at[0], || UNDER));
        entries.begin(at[0]);
        assert!(entries.poison(&scene).is_some());

        assert!(is_tried_once(&mut entries, &scene, at[0], UNDER));
        assert!(!is_tried_once(&mut entries, &scene, at[0], UNDER));
    }

    /// A panic with no place after a frame that ended in an entry is no entry's: the note of that
    /// frame does not outlast it.
    ///
    /// Red-check: leave `recording` as it is in `begin_frame` and the list is held for
    /// it.
    /// ```diff
    /// src/painter/poisoned.rs
    /// -        self.recording = None;
    /// ```
    #[test]
    fn a_frame_takes_no_note_from_the_one_before() {
        let mut owner = SceneOwner::new();
        let mut entries = PoisonedEntries::default();
        let (scene, at) = lists(&mut owner, 0..1);
        entries.begin_frame();
        entries.begin(at[0]);

        entries.begin_frame();
        assert_eq!(entries.poison(&scene), None);
    }

    /// Of the entries that are due the one that waited longest is tried, whichever was repainted
    /// since and whichever the scene draws first.
    ///
    /// Red-check: take the latest frame for the turn and the third frame tries the
    /// first list again, which panicked in the first.
    /// ```diff
    /// src/painter/poisoned.rs
    /// -                (Some(turn), Some(since)) => Some(turn.min(since)),
    /// +                (Some(turn), Some(since)) => Some(turn.max(since)),
    /// ```
    #[test]
    fn the_entry_that_waited_longest_has_the_turn() {
        let mut owner = SceneOwner::new();
        let mut entries = PoisonedEntries::default();
        let broken = lists(&mut owner, 0..3);
        assert_eq!(frame(&mut entries, &broken), Some(4));
        for tried in [0, 1, 2] {
            let (scene, at) = lists(&mut owner, 0..3);
            entries.begin_frame();
            let turn = at
                .iter()
                .position(|at| entries.admits(&scene, *at, || UNDER));
            assert_eq!(turn, Some(tried));
            entries.begin(at[tried]);
            assert!(entries.poison(&scene).is_some());
            for at in &at {
                assert!(!entries.admits(&scene, *at, || UNDER), "one is tried");
            }
        }
    }

    /// An entry that waited for its turn and is again what it panicked on waits for nothing, so an
    /// idle window comes to rest.
    ///
    /// Red-check: keep `waits_since` of an entry met as it panicked and the first list
    /// does not get the turn again.
    /// ```diff
    /// src/painter/poisoned.rs
    ///              PanickedOn::Read(before) if **before == now => {
    /// -                held.waits_since = None;
    /// ```
    #[test]
    fn an_entry_that_is_what_it_panicked_on_again_waits_no_more() {
        let mut owner = SceneOwner::new();
        let mut entries = PoisonedEntries::default();
        let broken = lists(&mut owner, 0..2);
        assert_eq!(frame(&mut entries, &broken), Some(3));
        let repainted = lists(&mut owner, 0..2);
        assert_eq!(frame(&mut entries, &repainted), Some(2), "the first");
        assert!(entries.owes_a_frame(false), "the second waits");

        assert_eq!(
            frame(&mut entries, &broken),
            Some(1),
            "not the first's turn"
        );
        assert_eq!(frame(&mut entries, &broken), Some(2), "the first");
        assert!(!entries.owes_a_frame(false));
    }

    /// Another texture tries no entry that draws none: neither a list nor an effect layer.
    ///
    /// Red-check: make every held entry due in `textures_changed`.
    /// ```diff
    /// src/painter/poisoned.rs
    /// -            if matches!(&held.panicked_on, PanickedOn::Read(from) if from.draws_textures) {
    /// +            if matches!(&held.panicked_on, PanickedOn::Read(_)) {
    /// ```
    #[test]
    fn a_texture_tries_no_entry_that_draws_none() {
        let mut owner = SceneOwner::new();
        let mut entries = PoisonedEntries::default();
        let (scene, at) = lists(&mut owner, 0..1);
        assert!(is_tried_once(&mut entries, &scene, at[0], UNDER));
        entries.textures_changed();
        assert!(!is_tried_once(&mut entries, &scene, at[0], UNDER));

        let mut content = BoundaryContent::builder();
        content.push_effect(flui_layer::OpacityLayer::new(0.5), RenderId::new(1), 0);
        let entry = content.pop_effect().expect("the effect just pushed");
        let node = scene.root();
        owner.writer().push(SceneOp::Publish {
            node,
            content: Arc::new(content.finish()),
        });
        owner.apply(SURFACE).expect("the scene applies");
        let at = EntryAddress { node, entry };
        assert!(is_tried_once(&mut entries, owner.current(), at, UNDER));
        entries.textures_changed();
        assert!(!is_tried_once(&mut entries, owner.current(), at, UNDER));
    }

    /// A partial frame that draws a held entry again owes one more, a full one does not, and
    /// neither does the partial frame after them.
    ///
    /// Red-check: leave `drawn_again` as it is in `begin_frame` and each partial frame
    /// owes one more from then on.
    /// ```diff
    /// src/painter/poisoned.rs
    /// -        self.drawn_again = false;
    /// ```
    #[test]
    fn a_partial_frame_that_draws_an_entry_again_owes_one_more() {
        let mut owner = SceneOwner::new();
        let mut entries = PoisonedEntries::default();
        let broken = lists(&mut owner, 0..1);
        assert_eq!(frame(&mut entries, &broken), Some(2));

        let (scene, at) = lists(&mut owner, 0..1);
        entries.begin_frame();
        assert!(entries.admits(&scene, at[0], || UNDER));
        entries.begin(at[0]);
        entries.end(&scene);
        assert_eq!(
            [true, false].map(|it| entries.owes_a_frame(it)),
            [true, false]
        );
        entries.begin_frame();
        assert!(!entries.owes_a_frame(true));
    }

    /// A frame that came to no entry, being hidden, takes no entry's turn: the next tries the one
    /// that waited, and one repainted since waits, though the scene draws it first.
    ///
    /// Red-check: compare `met_in` with the number of the frame before, and the first
    /// list is tried.
    /// ```diff
    /// src/painter/poisoned.rs
    /// -        let last = self.held.values().map(|held| held.met_in).max();
    /// +        let last = Some(self.frame);
    /// ```
    #[test]
    fn a_frame_that_was_not_drawn_takes_no_turn() {
        let mut owner = SceneOwner::new();
        let mut entries = PoisonedEntries::default();
        let broken = lists(&mut owner, 0..2);
        assert_eq!(frame(&mut entries, &broken), Some(3));
        let repainted = lists(&mut owner, 0..2);
        assert_eq!(frame(&mut entries, &repainted), Some(2), "the first");

        entries.begin_frame();
        assert!(!entries.owes_a_frame(false));
        let (scene, at) = lists(&mut owner, 0..2);
        entries.begin_frame();
        let recorded: Vec<bool> = at
            .iter()
            .map(|at| entries.admits(&scene, *at, || UNDER))
            .collect();
        assert_eq!(recorded, [false, true]);
    }

    /// The record holds [`MOST_HELD`] entries, and the frame that brings one more fails, since none
    /// that the scene has is dropped for it. Those the scene has no more make room.
    ///
    /// Red-check: insert past the bound and the frame of one list more is drawn.
    /// ```diff
    /// src/painter/poisoned.rs
    /// -        if self.held.len() >= MOST_HELD {
    /// -            return None;
    /// -        }
    /// ```
    /// Keep the entries that are gone, and the scene of other lists fails.
    /// ```diff
    /// src/painter/poisoned.rs
    /// -            self.held.retain(|place, _| place.is_in(scene));
    /// ```
    #[test]
    fn a_record_holds_so_many_entries_and_drops_those_that_are_gone() {
        let mut owner = SceneOwner::new();
        let mut entries = PoisonedEntries::default();
        let full = lists(&mut owner, 0..MOST_HELD);
        assert_eq!(frame(&mut entries, &full), Some(MOST_HELD + 1));
        assert_eq!(frame(&mut entries, &full), Some(1), "each is left out");

        let one_more = lists(&mut owner, 0..MOST_HELD + 1);
        assert_eq!(frame(&mut entries, &one_more), None);
        assert_eq!(entries.len(), MOST_HELD);

        let others = lists(&mut owner, MOST_HELD..MOST_HELD + 3);
        assert_eq!(frame(&mut entries, &others), Some(4));
        assert_eq!(entries.len(), 3, "the lists of the scene before are gone");
    }
}
