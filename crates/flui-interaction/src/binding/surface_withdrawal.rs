//! The end of what an embedded surface has open, when the surface stops
//! showing the subtree its input was routed to (ADR-0207 §5).

use flui_foundation::PopupId;

use super::{GestureBinding, hit_test_once::HitTestOnce, terminal_hit_test};
use crate::{
    containment::{caught, keep_first},
    events::{CancelReason, PointerCancel, PointerEvent},
    gesture::{ContestCancel, arena::GestureArena},
    ids::{EmbeddedSurfaceId, InputSurface},
};

impl GestureBinding {
    /// End everything `surface` has open: its contacts hear a `Cancel` and the
    /// rest of each is refused until a fresh Down, every arena contest a Down
    /// on it opened ends without a winner, one held after its contact ended
    /// included, and its deadlines with it, its touchpad swipes are cancelled, its wheel latches and
    /// pan-zoom sessions end, its queued hover moves are dropped, and each
    /// source hovering it exits what it hovered there and is forgotten. The
    /// window and other surfaces keep theirs.
    ///
    /// An embedder calls it when the surface stops showing the subtree its
    /// input went to: a contact that began over the old subtree, in its
    /// coordinates, must not continue into another one, or into none.
    /// `UiRuntime::rebind_surface` and `UiRuntime::release_surface` call it.
    /// Must run inside the owner lane scope, like every other dispatch on this
    /// binding.
    ///
    /// # Panics
    ///
    /// The first panic of a handler it runs, once every contact, swipe and
    /// source of the surface has ended.
    pub fn withdraw_surface(&self, surface: EmbeddedSurfaceId) {
        self.withdraw(InputSurface::Embedded(surface));
    }

    /// [`Self::withdraw_surface`] for the surface of `popup`, whose page left the tree or gave its
    /// place to another (ADR-0536 §6).
    ///
    /// # Panics
    ///
    /// As [`Self::withdraw_surface`].
    pub fn withdraw_popup(&self, popup: PopupId) {
        self.withdraw(InputSurface::Popup(popup));
    }

    /// Ends everything `surface`, any but the window, has open.
    fn withdraw(&self, surface: InputSurface) {
        if self.close.is_closed() {
            return;
        }
        self.dispatch(|| {
            let now = crate::events::interaction_now(self.clock.as_ref());
            // Signal admissions are withdrawn before the first callback runs.
            let orphans = self.scrolls.withdraw_surface(surface);
            let native = self.pan_zooms.withdraw_surface(surface);
            let mut first_panic = self.drop_queued_hovers(|(on, _), _| on == surface);
            self.cancel_orphaned_scroll_contacts(orphans, now, &mut first_panic);
            self.retire_pan_zoom_sequences(native, &mut first_panic);
            for swipe in self.touchpad_swipes.close_surface(surface) {
                if self.close.withholds_delivery() {
                    swipe.path.retire_metadata(&mut first_panic);
                    continue;
                }
                self.cancel_touchpad_swipe(swipe, &mut first_panic);
            }
            let contacts = self.contacts.contacts(None);
            for contact in contacts
                .into_iter()
                .filter(|contact| contact.surface == surface)
            {
                if self.close.withholds_delivery() {
                    break;
                }
                // A handler run by an earlier iteration may have ended or
                // replaced this sequence.
                if !self
                    .contacts
                    .is_current(contact.pointer.id, contact.sequence)
                {
                    continue;
                }
                let cancel = PointerEvent::Cancel(PointerCancel::new(
                    contact.pointer,
                    contact.time,
                    CancelReason::Platform,
                ));
                let delivered = caught(|| {
                    let _dispatched = self.scoped_dispatched();
                    self.handle_pointer_event_after_signal_withdrawal(
                        surface,
                        &cancel,
                        HitTestOnce::new(&mut Some(terminal_hit_test)),
                        &mut first_panic,
                    );
                });
                keep_first(&mut first_panic, delivered, "withdrawn-surface cancel");
                // The pointer may still be pressed: what the surface reports of
                // it until a fresh Down belongs to no contact.
                if !self.contacts.contains(contact.pointer.id) {
                    self.contacts.refuse_released(contact.pointer);
                }
            }
            // A contest the surface's ended contacts left held (a double tap
            // waiting for its second tap) or open ends with them: its member
            // must not decide later, nor compare a later contact with one
            // reported in the coordinates of the subtree the surface left.
            let held = self.arena.detach_surface(surface);
            if self.close.withholds_delivery() {
                self.arena.defer_withdrawn(held);
            } else {
                let abandoned =
                    caught(|| GestureArena::abandon_detached(held, ContestCancel::Abandoned));
                keep_first(&mut first_panic, abandoned, "withdrawn-surface arena");
                if !self.close.withholds_delivery() {
                    let left = caught(|| self.mouse_tracker.dispatch_surface_left(surface));
                    keep_first(&mut first_panic, left, "withdrawn-surface hover");
                }
            }
            first_panic.resume();
        });
    }
}
