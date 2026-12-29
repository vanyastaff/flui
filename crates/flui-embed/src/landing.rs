//! Whose a pointer is: the interface's, or the application's under it.

use flui_interaction::events::{PointerEvent, PointerEventExt as _, PointerId};
use smallvec::SmallVec;

/// How many contacts are remembered. An application that never ends its contacts has the oldest
/// forgotten.
const CONTACTS: usize = 32;

/// Which contacts began on the interface. One belongs until it ends to whichever it began on,
/// wherever it moves: a drag off a slider still moves it, and a turn of the scene does not stop
/// where it passes under a panel.
#[derive(Debug, Default)]
pub(crate) struct Landings {
    contacts: SmallVec<[(PointerId, bool); 4]>,
}

impl Landings {
    /// Whether `event` is the interface's. `lands` answers where it is now, and is asked only of
    /// an event that belongs to no contact.
    pub(crate) fn takes(&mut self, event: &PointerEvent, lands: impl FnOnce() -> bool) -> bool {
        let Some(id) = event.pointer_id() else {
            return false;
        };
        let held = self.contacts.iter().position(|(contact, _)| *contact == id);
        match event {
            PointerEvent::Down(_) => {
                let landed = lands();
                if let Some(at) = held {
                    self.contacts.remove(at);
                } else if self.contacts.len() == CONTACTS {
                    self.contacts.remove(0);
                }
                self.contacts.push((id, landed));
                landed
            }
            PointerEvent::Up(_) | PointerEvent::Cancel(_) => {
                held.map_or_else(lands, |at| self.contacts.remove(at).1)
            }
            // It says where the pointer went, and both sides end a hover on it.
            PointerEvent::Leave(_) => false,
            _ => held.map_or_else(lands, |at| self.contacts[at].1),
        }
    }

    /// Forgets every contact: the interface ended them.
    pub(crate) fn clear(&mut self) {
        self.contacts.clear();
    }
}
