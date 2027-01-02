//! What a painter says to its interface, and what the interface lends every painter of its own.

use std::sync::Arc;

use flui_foundation::panic::CaughtPanic;
use flui_foundation::sync::CrossThreadMutex;
use flui_layer::{SurfaceAccess, TextureRegistry, TextureUpdates};
use flui_painting::paint::{Image, TextureId};
use flui_runtime::sink::{FrameSettlement, SubmitVerdict};
use smallvec::SmallVec;

use crate::frame::{EmbeddedFrame, FrameLink};
use crate::wake::LoopWake;

/// The end of an interface its painter holds, from [`EmbeddedUi::link`](crate::EmbeddedUi::link).
///
/// It is `Send`: the application moves it to the thread it draws on and gives it to
/// [`EmbeddedPainter::try_new`](super::EmbeddedPainter::try_new). An interface listens to the
/// newest one it made and to no other.
#[must_use = "an interface is drawn by the painter this is given to"]
pub struct PaintLink {
    shared: Arc<PainterLink>,
    ticket: u64,
}

impl std::fmt::Debug for PaintLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PaintLink")
            .field("newest", &self.is_newest())
            .finish_non_exhaustive()
    }
}

impl PaintLink {
    pub(super) fn frames(&self) -> &Arc<FrameLink> {
        &self.shared.frames
    }

    /// Whether the interface made no link after this one.
    pub(super) fn is_newest(&self) -> bool {
        self.shared.painter_messages.lock().newest == self.ticket
    }

    /// Asks the interface for a frame that draws the whole picture, for `owed`.
    pub(super) fn owe(&self, owed: PictureOwed) {
        self.shared.say(self.ticket, |painter_messages| {
            painter_messages.owe(owed);
        });
    }

    /// Settles `frame` with `verdict` and what `with` adds to it, and wakes the application.
    ///
    /// A failure of an older painter settles as skipped: it says nothing of the one that draws
    /// now, whose first frame would wait for it. The settlement is left under the lock that a new
    /// link and [`owe`](Self::owe) take, so the interface hears a failure before the word that
    /// ends its wait ([`PainterLink::take_owed`]).
    pub(super) fn settle(
        &self,
        mut frame: EmbeddedFrame,
        verdict: SubmitVerdict,
        with: impl FnOnce(FrameSettlement) -> FrameSettlement,
    ) {
        {
            let painter_messages = self.shared.painter_messages.lock();
            let verdict = match verdict {
                SubmitVerdict::Presented | SubmitVerdict::NoPresent => verdict,
                _ if painter_messages.newest != self.ticket => SubmitVerdict::Skipped,
                _ => verdict,
            };
            frame.leave(verdict, with);
        }
        // Outside the lock, as is the end of the frame, which may hold a scene: both run the
        // application's code.
        self.shared.wake.wake();
    }

    /// Hands the interface a panic of the code a frame drew, for it to report as its own.
    pub(super) fn report(&self, caught: CaughtPanic) {
        self.shared.say(self.ticket, move |painter_messages| {
            painter_messages.panics.push(caught);
        });
    }

    /// What a late answer of the browser asks for, from whatever thread hears it.
    pub(super) fn fault_told_late(&self) -> impl Fn() + Send + Sync + 'static {
        let (shared, ticket) = (Arc::clone(&self.shared), self.ticket);
        move || {
            shared.say(ticket, |painter_messages| {
                painter_messages.owe(PictureOwed::Again);
            });
        }
    }

    /// The images of the interface's external textures that changed since the last call; all it
    /// has for a painter that was given none yet. None for a painter of an older link, which would
    /// take them from the one that draws.
    pub(super) fn textures(&self, first: bool) -> TextureUpdates {
        self.shared.textures.take(self.ticket, first)
    }
}

/// Why the interface owes its painter the whole picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum PictureOwed {
    /// The picture that stands lacks something, or holds a fault, that the next draw repairs.
    Again,
    /// Nothing stands: the painter or its device is new. A frame the last one failed waits for
    /// nothing any more.
    Anew,
}

/// What the painters of an interface said since its last turn.
#[derive(Default)]
struct PainterMessages {
    /// The ticket of the newest link.
    newest: u64,
    owed: Option<PictureOwed>,
    /// How many times a picture was owed.
    words: u64,
    panics: Vec<CaughtPanic>,
}

impl PainterMessages {
    fn owe(&mut self, owed: PictureOwed) {
        self.owed = self.owed.max(Some(owed));
        self.words += 1;
    }
}

/// The side of the link the interface keeps, shared with each [`PaintLink`] it makes.
pub(crate) struct PainterLink {
    frames: Arc<FrameLink>,
    painter_messages: CrossThreadMutex<PainterMessages>,
    textures: LentTextures,
    wake: Arc<LoopWake>,
}

impl PainterLink {
    pub(crate) fn new(
        frames: Arc<FrameLink>,
        textures: TextureRegistry,
        wake: Arc<LoopWake>,
    ) -> Self {
        Self {
            frames,
            painter_messages: CrossThreadMutex::default(),
            textures: LentTextures {
                registry: textures,
                kept: CrossThreadMutex::default(),
            },
            wake,
        }
    }

    /// Makes the link the interface listens to from now on, for a painter that holds nothing.
    pub(crate) fn link(self: &Arc<Self>) -> PaintLink {
        let ticket = {
            let mut painter_messages = self.painter_messages.lock();
            painter_messages.newest += 1;
            painter_messages.owe(PictureOwed::Anew);
            painter_messages.newest
        };
        // Outside the lock: the wake is the application's code.
        self.wake.wake();
        PaintLink {
            shared: Arc::clone(self),
            ticket,
        }
    }

    /// Leaves word for the interface's next turn and asks for it; one of an older link is not
    /// heard.
    fn say(&self, ticket: u64, word: impl FnOnce(&mut PainterMessages)) {
        {
            let mut painter_messages = self.painter_messages.lock();
            if painter_messages.newest != ticket {
                return;
            }
            word(&mut painter_messages);
        }
        // Outside the lock: the wake is the application's code.
        self.wake.wake();
    }

    /// Whether something was said that no turn has heard.
    pub(crate) fn has_word(&self) -> bool {
        let painter_messages = self.painter_messages.lock();
        painter_messages.owed.is_some() || !painter_messages.panics.is_empty()
    }

    /// How many times a picture was owed so far, for [`take_owed`](Self::take_owed).
    pub(crate) fn words(&self) -> u64 {
        self.painter_messages.lock().words
    }

    /// The picture owed, unless more was said than the `words` read before the settlements were
    /// taken: a frame may have failed since, and the word that ends its wait stays for the turn
    /// that hears of it.
    pub(crate) fn take_owed(&self, words: u64) -> Option<PictureOwed> {
        let mut painter_messages = self.painter_messages.lock();
        if painter_messages.words == words {
            painter_messages.owed.take()
        } else {
            None
        }
    }

    /// The oldest panic not taken yet. One at a time: a report of one may unwind, which leaves the
    /// rest for the next turn.
    pub(crate) fn take_panic(&self) -> Option<CaughtPanic> {
        let mut painter_messages = self.painter_messages.lock();
        (!painter_messages.panics.is_empty()).then(|| painter_messages.panics.remove(0))
    }
}

/// The external textures of the interface, taken from its registry by whichever painter draws.
///
/// A registry gives each image once, and a painter made again needs those the one before it took:
/// the newest of each is kept here, beside the engine's own hold on it.
struct LentTextures {
    registry: TextureRegistry,
    kept: CrossThreadMutex<KeptTextures>,
}

#[derive(Default)]
struct KeptTextures {
    updates: TextureUpdates,
    /// The ticket of the newest painter that was given any.
    given_to: u64,
}

impl LentTextures {
    fn take(&self, ticket: u64, all: bool) -> TextureUpdates {
        // What the newer images replace is dropped once the lock is let go: a surface may be the
        // application's to release.
        let (_replaced_frames, _replaced_surfaces, given) = {
            // Held over the registry's too, so that no other painter takes an image between the
            // two and has an older one kept over it.
            let mut kept = self.kept.lock();
            if ticket < kept.given_to {
                return TextureUpdates::default();
            }
            kept.given_to = ticket;
            let newer = self.registry.take_updates();
            if newer.is_empty() {
                return if all { shared(&kept.updates) } else { newer };
            }
            let kept = &mut kept.updates;
            let mut replaced_frames = SmallVec::<[Image; 2]>::new();
            let mut replaced_surfaces = SmallVec::<[SurfaceAccess; 2]>::new();
            take_displaced(kept, &newer, &mut replaced_frames, &mut replaced_surfaces);
            let given = if all {
                kept.frames.extend(newer.frames);
                kept.surfaces.extend(newer.surfaces);
                kept.retired.clear();
                shared(kept)
            } else {
                let changed = shared(&newer);
                kept.frames.extend(newer.frames);
                kept.surfaces.extend(newer.surfaces);
                kept.retired.clear();
                changed
            };
            (replaced_frames, replaced_surfaces, given)
        };
        given
    }
}

/// Removes from `kept` only the entries superseded or retired by `newer`, moving them into
/// `replaced_frames` and `replaced_surfaces` so they drop after `LentTextures::kept` unlocks.
fn take_displaced(
    kept: &mut TextureUpdates,
    newer: &TextureUpdates,
    replaced_frames: &mut SmallVec<[Image; 2]>,
    replaced_surfaces: &mut SmallVec<[SurfaceAccess; 2]>,
) {
    let held_count = kept.frames.len() + kept.surfaces.len();
    let newer_count = newer.retired.len() + newer.frames.len() + newer.surfaces.len();
    if held_count == 0 || newer_count == 0 {
        return;
    }
    if held_count.saturating_mul(newer_count) > 64 {
        let mut superseded: SmallVec<[u64; 16]> = newer
            .retired
            .iter()
            .copied()
            .chain(newer.frames.iter().map(|(id, _)| *id))
            .chain(newer.surfaces.iter().map(|(id, _)| *id))
            .map(TextureId::get)
            .collect();
        superseded.sort_unstable();
        replaced_frames.extend(
            kept.frames
                .extract_if(.., |(id, _)| superseded.binary_search(&id.get()).is_ok())
                .map(|(_, image)| image),
        );
        replaced_surfaces.extend(
            kept.surfaces
                .extract_if(.., |(id, _)| superseded.binary_search(&id.get()).is_ok())
                .map(|(_, surface)| surface),
        );
    } else {
        let superseded = |id: &TextureId| {
            newer.retired.contains(id)
                || newer.frames.iter().any(|(newer_id, _)| newer_id == id)
                || newer.surfaces.iter().any(|(newer_id, _)| newer_id == id)
        };
        replaced_frames.extend(
            kept.frames
                .extract_if(.., |(id, _)| superseded(id))
                .map(|(_, image)| image),
        );
        replaced_surfaces.extend(
            kept.surfaces
                .extract_if(.., |(id, _)| superseded(id))
                .map(|(_, surface)| surface),
        );
    }
}

/// The same images and surfaces, held once more.
fn shared(updates: &TextureUpdates) -> TextureUpdates {
    let mut same = TextureUpdates::from_frames(updates.frames.clone());
    same.surfaces.clone_from(&updates.surfaces);
    same.retired.clone_from(&updates.retired);
    same
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use flui_foundation::panic::FirstPanic;
    use flui_foundation::{PresentationAddress, PresentationId, UiRuntimeId};

    use flui_painting::paint::Image;

    use super::*;

    fn lent() -> LentTextures {
        LentTextures {
            registry: TextureRegistry::new(Arc::new(|| {})),
            kept: CrossThreadMutex::default(),
        }
    }

    fn image(side: u32) -> Image {
        Image::solid_color(side, side, flui_painting::styling::Color::RED)
    }

    /// A painter made again is given the newest image of every texture still registered, and one
    /// that has them what changed alone.
    #[test]
    fn a_painter_made_again_is_given_every_texture() {
        let textures = lent();
        let first = textures.registry.register().expect("an id");
        let second = textures.registry.register().expect("an id");
        first.submit_frame(image(1));
        second.submit_frame(image(2));
        assert_eq!(textures.take(1, true).frames.len(), 2);
        assert!(textures.take(1, false).is_empty());

        first.submit_frame(image(3));
        let changed = textures.take(1, false);
        assert_eq!(changed.changed().collect::<Vec<_>>(), [first.id()]);

        let gone = second.id();
        drop(second);
        assert_eq!(textures.take(1, false).retired, [gone]);
        let all = textures.take(1, true);
        assert_eq!(all.changed().collect::<Vec<_>>(), [first.id()]);
        assert_eq!(all.frames[0].1.width(), 3);
    }

    /// A painter of an older link, still drawing on its thread, takes no image from the one that
    /// has its place.
    #[test]
    fn an_older_painter_takes_no_texture() {
        let textures = lent();
        let texture = textures.registry.register().expect("an id");
        texture.submit_frame(image(1));
        assert_eq!(textures.take(1, true).frames.len(), 1);
        assert_eq!(textures.take(2, true).frames.len(), 1);

        texture.submit_frame(image(2));
        assert!(textures.take(1, false).is_empty());
        assert!(textures.take(1, true).is_empty());
        let given = textures.take(2, false);
        assert_eq!(given.frames[0].1.width(), 2);
    }

    /// A link and the wakes of its application.
    fn linked() -> (Arc<PainterLink>, Arc<AtomicUsize>) {
        let woken = Arc::new(AtomicUsize::new(0));
        let wakes = Arc::clone(&woken);
        let wake = Arc::new(LoopWake::new(Some(Box::new(move || {
            wakes.fetch_add(1, Ordering::SeqCst);
        }))));
        let address = PresentationAddress {
            ui_runtime_id: UiRuntimeId::new(1),
            presentation_id: PresentationId::new(1),
        };
        let frames = Arc::new(FrameLink::new(address, Arc::clone(&wake)));
        let link = PainterLink::new(frames, TextureRegistry::new(Arc::new(|| {})), wake);
        (Arc::new(link), woken)
    }

    /// A fault a browser tells late asks for the picture and wakes the application, until the
    /// interface is linked again.
    #[test]
    fn a_fault_told_late_asks_for_the_picture() {
        let (shared, woken) = linked();
        let first = shared.link();
        let told = first.fault_told_late();
        assert_eq!(shared.take_owed(shared.words()), Some(PictureOwed::Anew));
        woken.store(0, Ordering::SeqCst);
        told();
        assert_eq!(woken.load(Ordering::SeqCst), 1);
        assert_eq!(shared.take_owed(shared.words()), Some(PictureOwed::Again));

        let _second = shared.link();
        assert_eq!(shared.take_owed(shared.words()), Some(PictureOwed::Anew));
        told();
        assert_eq!(shared.take_owed(shared.words()), None);
    }

    /// A panic the engine held is the interface's to report, and wakes it. Each stays until it is
    /// taken: a report that unwinds costs the others nothing.
    #[test]
    fn a_panic_is_left_for_the_interface() {
        let (shared, woken) = linked();
        let link = shared.link();
        woken.store(0, Ordering::SeqCst);
        for painter in ["first", "second"] {
            let mut caught = FirstPanic::new();
            caught.contain(|| std::panic::panic_any(painter));
            link.report(caught.into_caught().expect("it panicked"));
        }
        assert_eq!(woken.load(Ordering::SeqCst), 2);
        for painter in ["first", "second"] {
            assert!(shared.has_word(), "{painter}");
            let caught = shared.take_panic().expect("the interface has it");
            assert_eq!(caught.payload().downcast_ref(), Some(&painter));
        }
        assert!(shared.take_panic().is_none());
    }

    /// A word said after a turn read how many there were stays for the next one, whose
    /// settlements hold what failed before it.
    #[test]
    fn a_word_said_during_a_turn_waits_for_the_next() {
        let (shared, _) = linked();
        let link = shared.link();
        let read = shared.words();
        link.owe(PictureOwed::Anew);
        assert_eq!(shared.take_owed(read), None);
        assert!(shared.has_word());
        assert_eq!(shared.take_owed(shared.words()), Some(PictureOwed::Anew));
    }

    #[test]
    fn displaced_textures_update_across_small_and_indexed_batches() {
        let textures = lent();
        let handles: Vec<_> = (0..12)
            .map(|i| {
                let handle = textures.registry.register().expect("an id");
                handle.submit_frame(image(i + 1));
                handle
            })
            .collect();
        assert_eq!(textures.take(1, true).frames.len(), 12);

        // Single-texture incremental update (< 64 product fast path).
        handles[3].submit_frame(image(103));
        let delta = textures.take(1, false);
        assert_eq!(delta.frames.len(), 1);
        assert_eq!(delta.frames[0].0, handles[3].id());
        assert_eq!(delta.frames[0].1.width(), 103);

        // Large batch (> 64 product indexed HashSet path: 12 held * 8 newer = 96 > 64).
        for (offset, handle) in handles[..8].iter().enumerate() {
            handle.submit_frame(image(200 + u32::try_from(offset).expect("fits")));
        }
        let batch = textures.take(1, false);
        assert_eq!(batch.frames.len(), 8);
        let full = textures.take(2, true);
        assert_eq!(full.frames.len(), 12);
    }
}
