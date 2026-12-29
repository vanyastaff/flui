//! The short sounds a system has of its own: a click, a tick and an alert
//! (ADR-0154 §3).
//!
//! A widget acquires [`SystemSounds`] through
//! `ctx.capability::<SoundCapability>()`. The marker and the handle live in
//! this contract crate because a framework widget names them (the barrier of
//! a dialog that must be answered); the system's sounds reach the handle
//! through a [`SoundBackend`] that a capability crate's provider builds.
//!
//! The sound, its loudness and whether it is heard are the user's and the
//! system's to settle. An application's own recordings are not here.

use std::fmt;
use std::rc::Rc;

use crate::capability::Capability;

/// The system-sound capability: `ctx.capability::<SoundCapability>()` hands
/// out [`SystemSounds`].
#[derive(Debug)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a capability marker has no values; it is only ever named"
)]
pub enum SoundCapability {}

impl Capability for SoundCapability {
    type Handle = SystemSounds;
    const NAME: &'static str = "system-sounds";
}

/// What a sound tells the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SystemSound {
    /// A control was pressed.
    Click,
    /// The value of a picker moved by one.
    Tick,
    /// The application needs an answer, or cannot do what was asked.
    Alert,
}

/// A system's sounds as [`SystemSounds`] reaches them.
///
/// Owner-local. It never calls back into the handle.
pub trait SoundBackend: 'static {
    /// Whether the system has a sound of its own for `sound`. The answer does
    /// not change while the backend lives.
    fn has(&self, sound: SystemSound) -> bool;

    /// Start `sound`, one the backend [`has`](Self::has), and return without
    /// waiting for its end.
    fn play(&self, sound: SystemSound);
}

/// A widget's way to the system's sounds.
///
/// Owner-thread (`!Send`), cheap to clone.
#[derive(Clone)]
pub struct SystemSounds {
    backend: Rc<dyn SoundBackend>,
}

impl SystemSounds {
    /// A handle over `backend`.
    #[must_use]
    pub fn new(backend: impl SoundBackend) -> Self {
        Self {
            backend: Rc::new(backend),
        }
    }

    /// Whether the system has a sound of its own for `sound`: a desktop has
    /// an alert, a phone has a click, and iOS a tick too.
    ///
    /// It does not say whether the user hears it: they may have silenced the
    /// device or switched its sounds off, which no system tells an
    /// application.
    #[must_use]
    pub fn has(&self, sound: SystemSound) -> bool {
        self.backend.has(sound)
    }

    /// Play `sound` where the system [`has`](Self::has) one for it, and
    /// nothing elsewhere: another sound in its place would tell the user
    /// something else.
    pub fn play(&self, sound: SystemSound) {
        if self.backend.has(sound) {
            self.backend.play(sound);
        }
    }
}

impl fmt::Debug for SystemSounds {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SystemSounds").finish_non_exhaustive()
    }
}
