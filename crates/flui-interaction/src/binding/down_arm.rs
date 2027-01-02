//! A contact's down: the hit test, the refusals, the admission with its tap record, and the
//! order the route, the regions and the arena hear it in (ADR-0424 §3).

use std::rc::Rc;

use flui_platform::input::pointer::{CancelReason, PointerCancel, PointerPress};

use super::{
    DetachedPointerSequence, GestureBinding, MAX_SIMULTANEOUS_POINTERS, first_click_route,
    hit_test_once::HitTestOnce,
    keep_only,
    pointer_sequences::{CachedPointerRoute, PointerSequence},
    tap_contact::{TapContact, TapEnd},
};
use crate::{
    containment::{FirstPanic, catch, caught, keep_first},
    events::{PointerEvent, PointerEventExt},
    ids::{InputSurface, PointerId},
    pointer::{DownHit, HitTestResult, PointerEventResampler, pointer_capture::ContactCapture},
};

impl GestureBinding {
    /// Arms `down` (`event`) on `surface`.
    ///
    /// After the hit test and the refusals: `admit` commits the route with its tap record
    /// (a route the pointer already had is ended first), the binding joins the contact as a
    /// hold when a live consuming region is outside, the route's targets hear the down, the
    /// hold latch is read, the regions hear `Down`, and the arena closes for the pointer
    /// unless the contact ended meanwhile.
    pub(super) fn arm_down(
        &self,
        surface: InputSurface,
        event: &PointerEvent,
        down: &PointerPress,
        pointer_id: PointerId,
        hit_test: HitTestOnce<'_>,
    ) {
        let mut first_panic = FirstPanic::new();
        // Cancel any open touchpad swipe sharing this pointer ID so its later
        // End/Cancelled cannot detach or sweep this new contact's arena.
        for earlier in self.touchpad_swipes.take_pointer(pointer_id) {
            if self.close.withholds_delivery() {
                earlier.path.retire_metadata(&mut first_panic);
                continue;
            }
            self.cancel_touchpad_swipe(earlier, &mut first_panic);
        }
        if self.close.is_closed() {
            keep_first(
                &mut first_panic,
                caught(|| drop(hit_test)),
                "closed down hit test retirement",
            );
            first_panic.resume();
            return;
        }
        let has_superseded_sequence = self.contacts.contains(pointer_id)
            || self.moves.contains_pointer(pointer_id)
            || self.arena.arena().has_active(pointer_id);
        if has_superseded_sequence {
            let cleanup = self.supersede(pointer_id);
            keep_first(&mut first_panic, cleanup, "superseded pointer teardown");
            if self.close.is_closed() {
                keep_first(
                    &mut first_panic,
                    caught(|| drop(hit_test)),
                    "closed down hit test retirement",
                );
                first_panic.resume();
                return;
            }
        }
        let position = event
            .position()
            .expect("BUG: Down carries a checked position");
        let mut lent = Some(hit_test);
        // The record is built here, in the closure that ran the hit test: nothing runs
        // between the walk and the liveness reads, and every later step sees the path
        // after the record took the marks of the whole of it.
        let mut hit_test =
            |first_panic: &mut FirstPanic| -> (HitTestResult, Option<Rc<TapContact>>) {
                let lent = lent
                    .take()
                    .expect("BUG: a Down hit-tests its position once");
                match catch(|| lent.answer(position)) {
                    Ok(DownHit::Unanswered) => (HitTestResult::new(), None),
                    Ok(DownHit::ScrollFed(path)) => (path, None),
                    Ok(DownHit::Answered {
                        path,
                        enclosing,
                        cut,
                    }) => {
                        let record = TapContact::build(
                            &self.tap_regions,
                            (&path, &enclosing, cut),
                            (down.pointer.kind, down.buttons(), position, down.press()),
                            || {
                                self.default_profiles
                                    .snapshot()
                                    .for_kind(down.pointer.kind)
                                    .clone()
                            },
                            first_panic,
                        );
                        DownHit::retire_enclosing_metadata(enclosing, first_panic);
                        (path, record)
                    }
                    Err(panic) => {
                        keep_first(first_panic, panic, "pointer Down hit test");
                        let lifecycle = caught(|| self.arena.arena().close(pointer_id));
                        keep_first(
                            first_panic,
                            lifecycle,
                            "pointer Down arena close after failed hit test",
                        );
                        std::mem::take(first_panic)
                            .into_caught()
                            .expect("BUG: the hit test's panic is held")
                            .raise();
                    }
                }
            };
        // A first click is decided by its hit path before it takes anything: a click no
        // first-click box holds only brought the window forward, so it evicts no contact at
        // the cap, spends no sequence identity, reaches no target or region and has its tail
        // refused. One a box holds reaches only the box's subtree, and is classified from
        // the whole path.
        let retire_first_click = |found: (HitTestResult, Option<Rc<TapContact>>),
                                  first_panic: &mut FirstPanic| {
            let (result, record) = found;
            result.retire_metadata(first_panic);
            let drop_record = crate::containment::caught(|| drop(record));
            keep_first(first_panic, drop_record, "first-click tap record drop");
        };
        let first_click_path = if down.is_first_click() {
            let (mut result, record) = hit_test(&mut first_panic);
            if self.close.is_closed() {
                retire_first_click((result, record), &mut first_panic);
                first_panic.resume();
                return;
            }
            let Some(route) = first_click_route(&result) else {
                self.contacts.refuse(pointer_id);
                retire_first_click((result, record), &mut first_panic);
                tracing::debug!(
                    ?pointer_id,
                    "a first click whose hit path holds no first-click box only activated its window"
                );
                first_panic.resume();
                return;
            };
            keep_only(&mut result, route, &mut first_panic);
            if self.close.is_closed() {
                retire_first_click((result, record), &mut first_panic);
                first_panic.resume();
                return;
            }
            Some((result, record))
        } else {
            None
        };
        // Minted before hit testing: an exhausted binding refuses the contact before any
        // target or region sees it, and never reissues an id.
        let Ok(sequence) = self.sequences.next().map(PointerSequence) else {
            self.contacts.refuse(pointer_id);
            if let Some(found) = first_click_path {
                retire_first_click(found, &mut first_panic);
            }
            tracing::warn!(
                ?pointer_id,
                "dropping Down: input sequence identities are exhausted"
            );
            first_panic.resume();
            return;
        };
        // A backend that never reuses pointer ids leaves a contact behind for every Up it
        // lost: at the cap, the oldest is one of those, and gives way to the contact pressed
        // now.
        if self.contacts.len() >= MAX_SIMULTANEOUS_POINTERS
            && let Some(oldest) = self.contacts.oldest()
        {
            tracing::warn!(
                pointer_id = ?oldest.pointer.id,
                "simultaneous-pointer cap reached: cancelling the oldest contact"
            );
            // The cancellation's callbacks cannot admit a contact for the pointer this Down
            // is admitting: it would be replaced below without its terminal.
            let _incoming = self.contacts.try_retire(pointer_id);
            let cleanup = self.supersede(oldest.pointer.id);
            keep_first(
                &mut first_panic,
                cleanup,
                "oldest contact at the pointer cap",
            );
            if self.close.is_closed() {
                if let Some(found) = first_click_path {
                    retire_first_click(found, &mut first_panic);
                }
                keep_first(
                    &mut first_panic,
                    caught(|| drop(lent)),
                    "closed down hit test retirement",
                );
                first_panic.resume();
                return;
            }
        }

        // The cancellation's callbacks may have admitted contacts of their own; then this
        // Down finds no room, and its record, which no region heard, owes nothing.
        let active = self.contacts.len();
        if active >= MAX_SIMULTANEOUS_POINTERS {
            self.contacts.refuse(pointer_id);
            if let Some(found) = first_click_path {
                retire_first_click(found, &mut first_panic);
            }
            tracing::warn!(
                ?pointer_id,
                active,
                "dropping Down: simultaneous-pointer cap reached"
            );
            first_panic.resume();
            return;
        }
        let (result, tap) = match first_click_path {
            Some(found) => found,
            None => hit_test(&mut first_panic),
        };
        if self.close.is_closed() {
            retire_first_click((result, tap), &mut first_panic);
            first_panic.resume();
            return;
        }

        let token = Self::resolve_route(&result);
        // Hit entries contain inert target identities and transforms; the resolved token
        // owns the actual admitted handler route. Retire metadata under containment so a
        // panicking payload destructor cannot leak `token` or replace `first_panic`.
        result.retire_metadata(&mut first_panic);
        if self.close.is_closed() {
            let release = Self::release_route_capturing_panic(token);
            keep_first(&mut first_panic, release, "closed down route release");
            keep_first(
                &mut first_panic,
                caught(|| drop(tap)),
                "closed down tap record drop",
            );
            first_panic.resume();
            return;
        }
        self.publish_contact_sequence(pointer_id, sequence.0, surface);
        let capture = ContactCapture::new(
            down.pointer,
            sequence.0.get(),
            self.capture_wake.borrow().clone(),
        );
        let resampler = self.is_resampling_enabled().then(|| {
            let resampler = PointerEventResampler::new(pointer_id);
            resampler.start_tracking();
            resampler
        });
        // Clear any stale motion latch on this pointer before admitting the fresh contact.
        self.arena.arena().release_motion_latch(pointer_id);
        // 1. `admit`. A route a callback earlier in this arm admitted for the pointer
        //    ends here: its targets, regions and arena members hear its cancel.
        let replaced = self.contacts.admit(
            pointer_id,
            CachedPointerRoute {
                token: token.clone(),
                sequence,
                surface,
                capture,
                resampler,
                pointer: down.pointer,
                press: down.press(),
                time: down.sample.time,
                tap: tap.clone(),
            },
        );
        if let Some(replaced) = replaced {
            let (route, owed) = replaced.end(TapEnd::Cancel);
            route.capture.end();
            let cancel = PointerEvent::Cancel(PointerCancel::new(
                route.pointer,
                route.time,
                CancelReason::Superseded,
            ));
            // The cancellation belongs to the replaced contact's own sequence, not to the
            // incoming one's.
            let _dispatched = self.scoped_dispatched();
            self.publish_contact_sequence(pointer_id, route.sequence.0, route.surface);
            let cleanup = self.finish_terminal_sequence(
                &cancel,
                DetachedPointerSequence {
                    cached: Some(route),
                    tap: owed,
                    pending_moves: self.moves.remove_pointer(pointer_id),
                    arena: self.arena.detach(pointer_id),
                },
            );
            keep_first(&mut first_panic, cleanup, "replaced pointer teardown");
            self.arena.arena().release_motion_latch(pointer_id);
            // Callbacks during replaced-contact cleanup may have cancelled or
            // replaced this newly admitted contact before steps 2 and 3 run.
            if !self.contacts.is_current(pointer_id, sequence) {
                first_panic.resume();
                return;
            }
        }
        // 2. The hold, before any target hears the down.
        if let Some(tap) = tap.as_ref() {
            tap.join_hold(self.arena.arena(), pointer_id, &mut first_panic);
        }
        // 3. The route's dispatch of the down.
        let delivered = self.dispatch_event(event, token.as_ref());
        keep_first(&mut first_panic, delivered, "pointer Down dispatch");
        if let Some(tap) = tap.as_ref() {
            // 4. The hold latch: every hold has joined, and the arena has not closed.
            if !tap.is_ended() {
                tap.latch_hold(self.arena.arena(), pointer_id);
            }
            // 5. The regions hear `Down`, each only while the record is open.
            if let Some(owed) =
                tap.deliver_down(|| self.close.withholds_delivery(), &mut first_panic)
            {
                self.owed_taps.borrow_mut().push(owed);
            }
            // 6. A contact that ended in step 3 or 5 had its terminal run for its targets
            //    and its arena by whatever ended it; the pointer may name another contact.
            if tap.is_ended() {
                first_panic.resume();
                return;
            }
        }
        // A handler in step 3 may have ended or replaced this contact even with no tap
        // region registered; closing the arena then would close the replacement's contest.
        if !self.contacts.is_current(pointer_id, sequence) {
            first_panic.resume();
            return;
        }
        // 7. The arena's close for the pointer.
        let lifecycle = caught(|| self.arena.arena().close(pointer_id));
        keep_first(&mut first_panic, lifecycle, "pointer Down arena close");
        first_panic.resume();
    }
}
