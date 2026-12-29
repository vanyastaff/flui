//! The double of the system's sounds (ADR-0154 §10, ADR-0243 D4).

use std::cell::RefCell;
use std::rc::Rc;

use crate::sound::{SoundBackend, SystemSound};

/// A system that has the sounds it was given and records each it plays; the
/// default one has every sound.
///
/// Cheap to clone; clones share the record, so a test keeps one and hands
/// another to the provider.
#[derive(Clone, Debug, Default)]
pub struct RecordedSounds {
    only: Option<Rc<[SystemSound]>>,
    played: Rc<RefCell<Vec<SystemSound>>>,
}

impl RecordedSounds {
    /// A system that has `sounds` and no other.
    #[must_use]
    pub fn only(sounds: &[SystemSound]) -> Self {
        Self {
            only: Some(sounds.into()),
            played: Rc::default(),
        }
    }

    /// What was played since the last call, in order.
    #[must_use]
    pub fn take_played(&self) -> Vec<SystemSound> {
        self.played.take()
    }
}

impl SoundBackend for RecordedSounds {
    fn has(&self, sound: SystemSound) -> bool {
        self.only.as_ref().is_none_or(|only| only.contains(&sound))
    }

    fn play(&self, sound: SystemSound) {
        self.played.borrow_mut().push(sound);
    }
}
