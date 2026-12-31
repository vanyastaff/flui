//! Open touchpad swipes: the hit path each one took at its start.
//!
//! A swipe is a gesture, not a scroll: its `Start` is hit-tested once where
//! the pointer rests, and every later phase is delivered along that path,
//! wherever the content under the pointer moves meanwhile. The arena keys its
//! contest by the swipe's pointer, so the recognizers its `Start` reached
//! compete for it as they would for a contact.

use crate::containment::keep_first;
use std::cell::RefCell;

use flui_foundation::InputSequenceId;
use flui_platform::input::pointer::{
    CancelReason, DeviceId, TouchpadSwipeEvent, TouchpadSwipePhase,
};
use smallvec::SmallVec;

use super::{
    GestureBinding, hit_test_once::HitTestOnce, pointer_sequences::MAX_SIMULTANEOUS_POINTERS,
};
use crate::{
    containment::{FirstPanic, caught},
    events::{PointerEvent, PointerEventExt as _},
    gesture::{ContestCancel, arena::GestureArena},
    ids::{InputSurface, PointerId},
    pointer::HitTestResult,
};

/// One open swipe.
pub(super) struct OpenSwipe {
    pub(super) surface: InputSurface,
    pub(super) sequence: InputSequenceId,
    /// The last event delivered, from which a cancel the binding owes is built.
    pub(super) last: TouchpadSwipeEvent,
    pub(super) path: HitTestResult,
}

impl OpenSwipe {
    pub(super) fn pointer(&self) -> PointerId {
        self.last.pointer().id
    }
}

/// The swipes open on every surface, at most [`MAX_SIMULTANEOUS_POINTERS`].
#[derive(Default)]
pub(super) struct TouchpadSwipes {
    open: RefCell<SmallVec<[OpenSwipe; 1]>>,
}

impl TouchpadSwipes {
    /// Remove only open swipes on `pointer` (on any surface), without evicting
    /// unrelated swipes at the simultaneous-pointer cap.
    pub(super) fn take_pointer(&self, pointer: PointerId) -> SmallVec<[OpenSwipe; 1]> {
        let mut open = self.open.borrow_mut();
        let mut taken = SmallVec::new();
        let mut index = 0;
        while index < open.len() {
            if open[index].pointer() == pointer {
                taken.push(open.remove(index));
            } else {
                index += 1;
            }
        }
        taken
    }

    /// Remove the swipes a new swipe on `pointer` displaces before it opens:
    /// any open swipe on `pointer` (on any surface, since the gesture arena is
    /// keyed by `PointerId`) and the oldest swipe once the bound is reached.
    pub(super) fn take_displaced(&self, pointer: PointerId) -> SmallVec<[OpenSwipe; 1]> {
        let mut open = self.open.borrow_mut();
        let mut displaced = SmallVec::new();
        let mut index = 0;
        while index < open.len() {
            if open[index].pointer() == pointer {
                displaced.push(open.remove(index));
            } else {
                index += 1;
            }
        }
        if open.len() >= MAX_SIMULTANEOUS_POINTERS {
            displaced.push(open.remove(0));
        }
        displaced
    }

    /// Number of currently open swipes.
    pub(super) fn len(&self) -> usize {
        self.open.borrow().len()
    }

    /// Whether any open swipe already tracks `pointer`.
    pub(super) fn contains_pointer(&self, pointer: PointerId) -> bool {
        self.open
            .borrow()
            .iter()
            .any(|held| held.pointer() == pointer)
    }

    /// Insert a newly opened swipe after its displaced predecessors were cancelled.
    pub(super) fn insert(
        &self,
        surface: InputSurface,
        sequence: InputSequenceId,
        swipe: TouchpadSwipeEvent,
        path: HitTestResult,
    ) {
        self.open.borrow_mut().push(OpenSwipe {
            surface,
            sequence,
            last: swipe,
            path,
        });
    }

    /// Whether `sequence` is still the open swipe of `(surface, pointer)`.
    pub(super) fn is_current(
        &self,
        surface: InputSurface,
        pointer: PointerId,
        sequence: InputSequenceId,
    ) -> bool {
        self.open.borrow().iter().any(|held| {
            held.surface == surface && held.pointer() == pointer && held.sequence == sequence
        })
    }

    /// The sequence and path of `swipe`'s open sequence on `surface`, recording
    /// `swipe` as its last event; `None` when it has none.
    pub(super) fn follow(
        &self,
        surface: InputSurface,
        swipe: TouchpadSwipeEvent,
    ) -> Option<(InputSequenceId, HitTestResult)> {
        let mut open = self.open.borrow_mut();
        let held = open
            .iter_mut()
            .find(|held| held.surface == surface && held.pointer() == swipe.pointer().id)?;
        held.last = swipe;
        Some((held.sequence, held.path.clone()))
    }

    /// Close `swipe`'s open sequence on `surface`, returning it.
    pub(super) fn close(
        &self,
        surface: InputSurface,
        swipe: &TouchpadSwipeEvent,
    ) -> Option<OpenSwipe> {
        let mut open = self.open.borrow_mut();
        let index = open
            .iter()
            .position(|held| held.surface == surface && held.pointer() == swipe.pointer().id)?;
        Some(open.remove(index))
    }

    /// Close every open swipe of `device`, returning them oldest first.
    pub(super) fn close_device(&self, device: DeviceId) -> SmallVec<[OpenSwipe; 1]> {
        let mut open = self.open.borrow_mut();
        let mut closed = SmallVec::new();
        let mut index = 0;
        while index < open.len() {
            if open[index].last.pointer().device == Some(device) {
                closed.push(open.remove(index));
            } else {
                index += 1;
            }
        }
        closed
    }

    /// Close every open swipe on `surface`, returning them oldest first.
    pub(super) fn close_surface(&self, surface: InputSurface) -> SmallVec<[OpenSwipe; 1]> {
        let mut open = self.open.borrow_mut();
        let mut closed = SmallVec::new();
        let mut index = 0;
        while index < open.len() {
            if open[index].surface == surface {
                closed.push(open.remove(index));
            } else {
                index += 1;
            }
        }
        closed
    }

    /// Close every open swipe, returning them oldest first.
    pub(super) fn drain(&self) -> SmallVec<[OpenSwipe; 1]> {
        std::mem::take(&mut *self.open.borrow_mut())
    }
}

impl GestureBinding {
    /// Deliver one event of a touchpad swipe along the path its `Start` took,
    /// and drive the arena contest keyed by its pointer: `Start` closes it
    /// once every recognizer on the path had the chance to join, `End` sweeps
    /// it, `Cancelled` abandons it. A phase of a swipe with no open sequence
    /// reaches no one.
    pub(super) fn handle_touchpad_swipe(
        &self,
        surface: InputSurface,
        event: &PointerEvent,
        swipe: &TouchpadSwipeEvent,
        hit_test: HitTestOnce<'_>,
    ) {
        let pointer = swipe.pointer().id;
        let arena = self.arena.arena();
        let mut first_panic = FirstPanic::new();
        match swipe.phase {
            TouchpadSwipePhase::Start => {
                let Ok(sequence) = self.sequences.next() else {
                    let dropped = caught(|| drop(hit_test));
                    keep_first(&mut first_panic, dropped, "touchpad swipe hit test drop");
                    first_panic.resume();
                    return;
                };
                let position = event
                    .position()
                    .expect("BUG: TouchpadSwipe carries a checked position");
                let path = hit_test
                    .answer(position)
                    .into_path_retiring(&mut first_panic);
                if self.close.is_closed() {
                    path.retire_metadata(&mut first_panic);
                    first_panic.resume();
                    return;
                }
                // Cancel displaced swipes before opening this one so their
                // callbacks cannot observe or close this new sequence.
                let displaced = self.touchpad_swipes.take_displaced(pointer);
                for earlier in displaced {
                    if self.close.withholds_delivery() {
                        earlier.path.retire_metadata(&mut first_panic);
                        continue;
                    }
                    self.cancel_touchpad_swipe(earlier, &mut first_panic);
                }
                if self.close.is_closed() {
                    path.retire_metadata(&mut first_panic);
                    first_panic.resume();
                    return;
                }
                // Supersede any active pointer contact sharing this pointer ID
                // before opening the swipe so their arenas do not collide.
                if self.contacts.contains(pointer)
                    || self.moves.contains_pointer(pointer)
                    || arena.has_active(pointer)
                {
                    let cleanup = self.supersede(pointer);
                    keep_first(
                        &mut first_panic,
                        cleanup,
                        "touchpad swipe superseded contact teardown",
                    );
                    if self.close.is_closed() {
                        path.retire_metadata(&mut first_panic);
                        first_panic.resume();
                        return;
                    }
                }
                // If a displaced callback reentrantly opened a swipe on the same
                // pointer or filled the table, evict once more, then refuse if
                // reentrancy still leaves the pointer occupied or the table full.
                let displaced_after = self.touchpad_swipes.take_displaced(pointer);
                for earlier in displaced_after {
                    if self.close.withholds_delivery() {
                        earlier.path.retire_metadata(&mut first_panic);
                        continue;
                    }
                    self.cancel_touchpad_swipe(earlier, &mut first_panic);
                }
                if self.close.is_closed()
                    || self.touchpad_swipes.contains_pointer(pointer)
                    || self.contacts.contains(pointer)
                    || arena.has_active(pointer)
                    || self.touchpad_swipes.len() >= MAX_SIMULTANEOUS_POINTERS
                {
                    path.retire_metadata(&mut first_panic);
                    first_panic.resume();
                    return;
                }
                self.touchpad_swipes
                    .insert(surface, sequence, *swipe, path.clone());
                self.publish_contact_sequence(pointer, sequence, surface);
                let delivered = self.dispatch_ephemeral(event, &path);
                keep_first(&mut first_panic, delivered, "touchpad swipe start");
                if !self.close.withholds_delivery()
                    && self.touchpad_swipes.is_current(surface, pointer, sequence)
                {
                    let closed = caught(|| arena.close(pointer));
                    keep_first(&mut first_panic, closed, "touchpad swipe arena close");
                }
                path.retire_metadata(&mut first_panic);
            }
            TouchpadSwipePhase::Update(_) => {
                if let Some((sequence, path)) = self.touchpad_swipes.follow(surface, *swipe) {
                    self.publish_contact_sequence(pointer, sequence, surface);
                    first_panic = self.dispatch_ephemeral(event, &path);
                    path.retire_metadata(&mut first_panic);
                }
                keep_first(
                    &mut first_panic,
                    caught(|| drop(hit_test)),
                    "touchpad swipe hit test drop",
                );
            }
            TouchpadSwipePhase::End | TouchpadSwipePhase::Cancelled => {
                let Some(open) = self.touchpad_swipes.close(surface, swipe) else {
                    keep_first(
                        &mut first_panic,
                        caught(|| drop(hit_test)),
                        "touchpad swipe hit test drop",
                    );
                    first_panic.resume();
                    return;
                };
                self.publish_contact_sequence(pointer, open.sequence, surface);
                // The swipe's own contest leaves the maps before user code
                // runs, so a contest a callback opens for the same pointer
                // (a newer start, a press reusing the id) is not the one
                // settled here.
                let contest = self.arena.detach(pointer);
                first_panic = self.dispatch_ephemeral(event, &open.path);
                if self.close.withholds_delivery() {
                    self.arena.defer_withdrawn(contest);
                } else {
                    let settled = caught(|| {
                        if swipe.phase == TouchpadSwipePhase::End {
                            arena.sweep_detached(contest);
                        } else {
                            GestureArena::abandon_detached(
                                contest,
                                ContestCancel::Pointer(CancelReason::Platform),
                            );
                        }
                    });
                    keep_first(&mut first_panic, settled, "touchpad swipe arena end");
                }
                open.path.retire_metadata(&mut first_panic);
                keep_first(
                    &mut first_panic,
                    caught(|| drop(hit_test)),
                    "touchpad swipe hit test drop",
                );
            }
        }
        first_panic.resume();
    }

    /// End a swipe the binding closed before its platform did: its path hears
    /// a `Cancelled`, and its contest is abandoned without a winner.
    pub(super) fn cancel_touchpad_swipe(&self, open: OpenSwipe, first_panic: &mut FirstPanic) {
        let mut cancel = open.last;
        cancel.phase = TouchpadSwipePhase::Cancelled;
        let _dispatched = self.scoped_dispatched();
        self.publish_contact_sequence(open.pointer(), open.sequence, open.surface);
        let contest = self.arena.detach(open.pointer());
        let delivered = self.dispatch_ephemeral(&PointerEvent::TouchpadSwipe(cancel), &open.path);
        keep_first(first_panic, delivered, "touchpad swipe cancel");
        if self.close.withholds_delivery() {
            self.arena.defer_withdrawn(contest);
        } else {
            let abandoned = caught(|| {
                GestureArena::abandon_detached(contest, ContestCancel::Abandoned);
            });
            keep_first(first_panic, abandoned, "touchpad swipe arena abandon");
        }
        open.path.retire_metadata(first_panic);
    }
}
