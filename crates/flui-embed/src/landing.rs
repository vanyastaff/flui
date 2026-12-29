//! Whose a pointer is: the interface's, or the application's under it.

use flui_interaction::events::{
    PanZoomPhase, PointerEvent, PointerEventExt as _, PointerId, PointerKind, TouchpadSwipePhase,
};
use smallvec::SmallVec;

/// How many contacts are remembered. An application that never ends its contacts has the oldest
/// forgotten.
const CONTACTS: usize = 32;

/// What of a pointer goes on from event to event. A pinch and a swipe of a touchpad are apart from a press of the
/// same pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Course {
    Contact,
    PanZoom,
    Swipe,
}

/// Where an event is in its [`Course`].
enum Step {
    Begins,
    GoesOn,
    Ends,
}

/// Which contacts began on the interface. One belongs until it ends to whichever it began on,
/// wherever it moves: a drag off a slider still moves it, and a turn of the scene does not stop
/// where it passes under a panel. An interface that let go of a contact, as one that was hidden
/// does, leaves it the interface's: the application never had its press.
#[derive(Debug, Default)]
pub(crate) struct Landings {
    contacts: SmallVec<[(PointerId, Course, bool); 4]>,
}

impl Landings {
    /// Whether `event` is the interface's. `lands` answers where it is now, and is asked only of
    /// an event that belongs to nothing that began before.
    pub(crate) fn takes(&mut self, event: &PointerEvent, lands: impl FnOnce() -> bool) -> bool {
        let Some(id) = event.pointer_id() else {
            return false;
        };
        let (course, step) = match event {
            PointerEvent::Down(_) => (Course::Contact, Step::Begins),
            PointerEvent::Up(_) | PointerEvent::Cancel(_) => (Course::Contact, Step::Ends),
            // With no button held it hovers, and the release was told to another window.
            PointerEvent::Move(motion)
                if motion.buttons.is_empty()
                    && matches!(
                        motion.pointer.kind,
                        PointerKind::Mouse | PointerKind::Pen { .. }
                    ) =>
            {
                self.end(id, Course::Contact);
                return lands();
            }
            // A locked pointer reports how its device moved in place of a move.
            PointerEvent::Move(_)
            | PointerEvent::ButtonChange(_)
            | PointerEvent::RawMotion(_)
            | PointerEvent::TouchpadHold(_) => (Course::Contact, Step::GoesOn),
            PointerEvent::PanZoom(gesture) => (
                Course::PanZoom,
                match gesture.phase {
                    PanZoomPhase::Start => Step::Begins,
                    PanZoomPhase::End | PanZoomPhase::Cancelled => Step::Ends,
                    _ => Step::GoesOn,
                },
            ),
            PointerEvent::TouchpadSwipe(swipe) => (
                Course::Swipe,
                match swipe.phase {
                    TouchpadSwipePhase::Start => Step::Begins,
                    TouchpadSwipePhase::End | TouchpadSwipePhase::Cancelled => Step::Ends,
                    TouchpadSwipePhase::Update(_) => Step::GoesOn,
                },
            ),
            // It says where the pointer went, and both sides end a hover on it.
            PointerEvent::Leave(_) => return false,
            // A wheel turns what is under it, whoever has the button that is held.
            _ => return lands(),
        };
        match step {
            Step::Begins => {
                let landed = lands();
                if self.end(id, course).is_none() && self.contacts.len() == CONTACTS {
                    self.contacts.remove(0);
                }
                self.contacts.push((id, course, landed));
                landed
            }
            Step::GoesOn => self
                .position(id, course)
                .map_or_else(lands, |at| self.contacts[at].2),
            Step::Ends => self.end(id, course).unwrap_or_else(lands),
        }
    }

    fn position(&self, id: PointerId, course: Course) -> Option<usize> {
        self.contacts
            .iter()
            .position(|held| (held.0, held.1) == (id, course))
    }

    /// Forgets what `id` had under way, and answers whose it was.
    fn end(&mut self, id: PointerId, course: Course) -> Option<bool> {
        let at = self.position(id, course)?;
        Some(self.contacts.remove(at).2)
    }
}
