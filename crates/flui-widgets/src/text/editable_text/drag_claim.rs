//! The field's place in the gesture arena for the contact that selects in it.
//!
//! A press places the caret at once, before the arena decides, so the field follows its contact
//! through its `Listener` ([`pointer`](super::pointer)). [`SelectionClaim`] takes that contact in
//! the arena once it drags a selection: a page that scrolls and a
//! [`SelectionArea`](crate::SelectionArea) around the field then lose it.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use flui_interaction::events::{PointerEvent, PointerEventExt};
use flui_interaction::gesture::{
    ArenaMembership, CancelOutcome, ContactEnd, DownTake, GestureArenaMember, GestureContest,
    GestureRecognizer, GestureSettingsProvider, PointerGestures, PrimaryContact,
};
use flui_interaction::pointer::PointerDispatch;
use flui_platform::input::pointer::PointerKind;
use flui_view::environment::GesturePolicy;

use super::press::{ContactMotion, SelectionDrag};
use crate::interaction::recognizer_attachment::RecognizerAttachment;
use crate::text::controller::TextEditingController;

/// Takes the contact of the field's drag once it selects, by what the drag's record says.
pub(super) struct SelectionClaim {
    contact: PrimaryContact,
    settings: GestureSettingsProvider,
    /// The field's contact. Its `Listener` handlers, which run before its recognizers, keep it.
    drag: Rc<Cell<Option<SelectionDrag>>>,
    controller: Rc<RefCell<TextEditingController>>,
}

impl GestureArenaMember for SelectionClaim {
    fn accept_gesture(&self, _: GestureContest) {}

    fn reject_gesture(&self, contest: GestureContest) {
        if self.contact.tracks_contest(contest) {
            let _ = self.contact.withdraw();
            if let Some(drag) = self.drag.get()
                && drag.contact == contest.pointer()
                && drag.touch
                && let ContactMotion::Selects {
                    anchor,
                    held_at: None,
                } = drag.motion
            {
                self.drag.set(None);
                // If an enclosing Scrollable claimed this touch contact on the
                // slop-crossing move after `Listener` already extended a
                // provisional drag selection, collapse back to the press anchor.
                let ctrl = self.controller.borrow().clone();
                ctrl.move_caret_to(
                    flui_painting::typography::TextPosition::downstream(anchor.0),
                    false,
                );
            }
        }
    }
}

impl GestureRecognizer for SelectionClaim {
    fn takes_down(&self, down: PointerDispatch<'_>) -> Option<DownTake> {
        matches!(down.local, PointerEvent::Down(_)).then_some(DownTake::Motion)
    }

    /// Shift with the arrows and a screen reader's own selection select as the drag does.
    fn gestures(&self) -> PointerGestures {
        PointerGestures::NONE
    }

    fn add_pointer(&self, down: PointerDispatch<'_>) {
        let Some(kind) = down.local.pointer_kind() else {
            return;
        };
        // Only the field's own contact can select: a second finger, or a button that opens the
        // menu, is left to the rest of the route.
        let own = self.drag.get().map(|drag| drag.contact);
        if own.is_some() && own == down.local.pointer_id() {
            // One that was the field's and is still down gives way, so this one can be claimed.
            let _ = self.contact.withdraw();
            let _ = self.contact.begin(down, &self.settings.snapshot_for(kind));
        }
    }

    fn handle_event(&self, dispatch: PointerDispatch<'_>) {
        let Some(pointer) = dispatch.local.pointer_id() else {
            return;
        };
        if !self.contact.tracks(pointer) {
            return;
        }
        match dispatch.local {
            PointerEvent::Move(_) => {
                let (Some(contact), Some(at)) =
                    (self.contact.current(), dispatch.global.position())
                else {
                    return;
                };
                let selects = self
                    .drag
                    .get()
                    .is_some_and(|drag| drag.contact == pointer && drag.takes_its_contact());
                let moved = at - contact.global;
                // A finger is claimed as soon as a scroll would take it. Any other contact is only
                // where a pan would, which leaves it to a widget in the text that pans.
                let left = if contact.kind == PointerKind::Touch {
                    contact.settings.exceeds_hit_slop(contact.kind, moved)
                } else {
                    contact.settings.exceeds_pan_slop_for(contact.kind, moved)
                };
                if selects && left {
                    self.contact.accept();
                }
            }
            PointerEvent::Up(_) => {
                let _ = self.contact.finish(ContactEnd::Withdrawn);
            }
            PointerEvent::Cancel(_) => {
                let _ = self.cancel();
            }
            _ => {}
        }
    }

    fn cancel(&self) -> CancelOutcome {
        match self.contact.withdraw() {
            Some(_) => CancelOutcome::Cancelled,
            None => CancelOutcome::Idle,
        }
    }
}

/// The [`SelectionClaim`] of a field, built for the arena it is in.
#[derive(Default)]
pub(super) struct FieldDragClaim {
    built: Option<(GesturePolicy, Rc<SelectionClaim>)>,
    pub(super) attachment: Rc<RecognizerAttachment<SelectionClaim>>,
}

impl FieldDragClaim {
    /// Builds the recognizer for `policy`, once per policy, over the field's contact `drag`.
    pub(super) fn build(
        &mut self,
        policy: GesturePolicy,
        drag: &Rc<Cell<Option<SelectionDrag>>>,
        controller: &Rc<RefCell<TextEditingController>>,
    ) {
        if self
            .built
            .as_ref()
            .is_some_and(|(built, _)| *built == policy)
        {
            return;
        }
        let claim = Rc::new_cyclic(|this: &Weak<SelectionClaim>| SelectionClaim {
            contact: PrimaryContact::new(ArenaMembership::new(
                policy.arena().clone(),
                this.clone(),
            )),
            settings: policy.settings().clone(),
            drag: Rc::clone(drag),
            controller: Rc::clone(controller),
        });
        self.attachment.attach(&claim);
        if let Some((_, outgoing)) = self.built.replace((policy, claim)) {
            let _ = outgoing.cancel();
        }
    }

    pub(super) fn dispose(&mut self) {
        self.attachment.clear();
        if let Some((_, claim)) = self.built.take() {
            let _ = claim.cancel();
        }
    }
}
