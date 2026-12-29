//! What a painter says to its interface, and what the interface lends every painter of its own.

use std::sync::Arc;

use flui_foundation::panic::CaughtPanic;
use flui_foundation::sync::CrossThreadMutex;
use flui_layer::{TextureRegistry, TextureUpdates};

use crate::frame::FrameLink;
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
        self.shared.said.lock().newest == self.ticket
    }

    /// Asks the interface for a frame that draws the whole picture, for `owed`.
    pub(super) fn owe(&self, owed: PictureOwed) {
        self.shared.say(self.ticket, |said| {
            said.owed = said.owed.max(Some(owed));
        });
    }

    /// Hands the interface a panic of the code a frame drew, for it to report as its own.
    pub(super) fn report(&self, caught: CaughtPanic) {
        self.shared
            .say(self.ticket, move |said| said.panics.push(caught));
    }

    /// What a late answer of the browser asks for, from whatever thread hears it.
    pub(super) fn fault_told_late(&self) -> impl Fn() + Send + Sync + 'static {
        let (shared, ticket) = (Arc::clone(&self.shared), self.ticket);
        move || {
            shared.say(ticket, |said| {
                said.owed = said.owed.max(Some(PictureOwed::Again));
            });
        }
    }

    /// The images of the interface's external textures that changed since the last call; all it
    /// has for a painter that was given none yet.
    pub(super) fn textures(&self, first: bool) -> TextureUpdates {
        self.shared.textures.take(first)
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
struct Said {
    /// The ticket of the newest link.
    newest: u64,
    owed: Option<PictureOwed>,
    panics: Vec<CaughtPanic>,
}

/// The side of the link the interface keeps, shared with each [`PaintLink`] it makes.
pub(crate) struct PainterLink {
    frames: Arc<FrameLink>,
    said: CrossThreadMutex<Said>,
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
            said: CrossThreadMutex::default(),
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
            let mut said = self.said.lock();
            said.newest += 1;
            said.newest
        };
        let link = PaintLink {
            shared: Arc::clone(self),
            ticket,
        };
        link.owe(PictureOwed::Anew);
        link
    }

    /// Leaves word for the interface's next turn and asks for it; one of an older link is not
    /// heard.
    fn say(&self, ticket: u64, word: impl FnOnce(&mut Said)) {
        {
            let mut said = self.said.lock();
            if said.newest != ticket {
                return;
            }
            word(&mut said);
        }
        // Outside the lock: the wake is the application's code.
        self.wake.wake();
    }

    /// Whether something was said that no turn has heard.
    pub(crate) fn has_word(&self) -> bool {
        let said = self.said.lock();
        said.owed.is_some() || !said.panics.is_empty()
    }

    pub(crate) fn take_owed(&self) -> Option<PictureOwed> {
        self.said.lock().owed.take()
    }

    pub(crate) fn take_panics(&self) -> Vec<CaughtPanic> {
        std::mem::take(&mut self.said.lock().panics)
    }
}

/// The external textures of the interface, taken from its registry by whichever painter draws.
///
/// A registry gives each image once, and a painter made again needs those the one before it took:
/// the newest of each is kept here, beside the engine's own hold on it.
struct LentTextures {
    registry: TextureRegistry,
    kept: CrossThreadMutex<TextureUpdates>,
}

impl LentTextures {
    fn take(&self, all: bool) -> TextureUpdates {
        let newer = self.registry.take_updates();
        if newer.is_empty() && !all {
            return newer;
        }
        // What the newer images replace is dropped once the lock is let go: a surface may be the
        // application's to release.
        let (_replaced, given) = {
            let mut kept = self.kept.lock();
            let replaced = shared(&kept);
            let changed = shared(&newer);
            kept.merge(newer);
            kept.retired.clear();
            let given = if all { shared(&kept) } else { changed };
            (replaced, given)
        };
        given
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
    use std::sync::Arc;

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
        assert_eq!(textures.take(true).frames.len(), 2);
        assert!(textures.take(false).is_empty());

        first.submit_frame(image(3));
        let changed = textures.take(false);
        assert_eq!(changed.changed().collect::<Vec<_>>(), [first.id()]);

        let gone = second.id();
        drop(second);
        assert_eq!(textures.take(false).retired, [gone]);
        let all = textures.take(true);
        assert_eq!(all.changed().collect::<Vec<_>>(), [first.id()]);
        assert_eq!(all.frames[0].1.width(), 3);
    }
}
