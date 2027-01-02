//! Hold on Down (ADR-0208 rule 4): a press on a moving scrollable stops it.
//!
//! The recognizer joins its contact's arena as a hold. The arena rejects the
//! contact's members that do not move, a tap or a long press, and refuses
//! such members joining later, so the press that stopped the motion never
//! becomes a tap; a drag or a scroll still competes and takes the contact
//! from the hold. Nothing is taken out of hit testing: which members lose is
//! the arena's rule, not the widget's.
//!
//! Attach it only while the scrollable moves, for instance through a
//! listener's admission predicate, and stop the motion in
//! [`on_hold`](HoldGestureRecognizerBuilder::on_hold).

use std::{
    cell::Cell,
    rc::{Rc, Weak},
};

use flui_foundation::{geometry::Offset, panic::FailureClass};
use flui_platform::input::capabilities::PointerKindSet;

use super::{
    ArenaMembership, CancelOutcome, ContactEnd, ContactId, ContactSnapshot, GestureRecognizer,
    PrimaryContact,
    callback_containment::{CallbackSequence, invoke_callback, retire_callbacks},
    recognizer::{admission_kind, is_primary_down},
};
use crate::gesture::observer::GestureContest;
use crate::{
    events::{PointerEvent, PointerEventExt, PointerKind},
    gesture::arena::{GestureArena, GestureArenaMember},
    gesture::settings::GestureSettings,
    pointer::PointerDispatch,
};

/// How a hold ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum HoldEnd {
    /// The contact lifted while the hold had it.
    Lifted,
    /// A moving member, a drag or a scroll, took the contact.
    Yielded,
    /// The contact or the recognizer was cancelled.
    Cancelled,
}

/// The contact that started a hold.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct HoldDetails {
    /// Root-space Down position.
    pub global_position: Offset<f64>,
    /// Receiving node's Down position.
    pub local_position: Offset<f64>,
    /// Device kind of the contact.
    pub kind: PointerKind,
    /// The input sequence of the contact; `None` in an arena no binding
    /// drives.
    pub sequence: Option<flui_foundation::InputSequenceId>,
}

type HoldCallback = Rc<dyn Fn(HoldDetails)>;
type ReleaseCallback = Rc<dyn Fn(HoldEnd)>;

#[derive(Default)]
struct HoldCallbacks {
    on_hold: Option<HoldCallback>,
    on_release: Option<ReleaseCallback>,
}

impl Drop for HoldCallbacks {
    fn drop(&mut self) {
        retire_callbacks!(self; on_hold, on_release);
    }
}

/// Holds a pressed contact on Down; see the `hold` module documentation.
pub struct HoldGestureRecognizer {
    contact: PrimaryContact,
    allowed_devices: PointerKindSet,
    callbacks: HoldCallbacks,
    /// The contact `on_hold` announced, owed one `on_release`.
    announced: Cell<Option<ContactId>>,
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<HoldGestureRecognizer>() <= 192);

impl std::fmt::Debug for HoldGestureRecognizer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HoldGestureRecognizer")
            .field("contact", &self.contact)
            .finish_non_exhaustive()
    }
}

/// Construction policy, frozen before the recognizer gains shared ownership.
#[must_use]
pub struct HoldGestureRecognizerBuilder {
    arena: GestureArena,
    allowed_devices: PointerKindSet,
    callbacks: HoldCallbacks,
}

impl std::fmt::Debug for HoldGestureRecognizerBuilder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HoldGestureRecognizerBuilder")
            .finish_non_exhaustive()
    }
}

impl HoldGestureRecognizerBuilder {
    /// Admit only contacts of these device kinds (ADR-0208 rule 1).
    pub fn allowed_devices(mut self, devices: PointerKindSet) -> Self {
        self.allowed_devices = devices;
        self
    }

    /// Called once the hold joined its contact's arena, after the members it
    /// beats were rejected: stop the motion here.
    pub fn on_hold(mut self, callback: impl Fn(HoldDetails) + 'static) -> Self {
        self.callbacks.on_hold = Some(Rc::new(callback));
        self
    }

    /// Called once per hold when it ends: resume or settle the motion here
    /// unless a drag of the same scrollable took the contact.
    pub fn on_release(mut self, callback: impl Fn(HoldEnd) + 'static) -> Self {
        self.callbacks.on_release = Some(Rc::new(callback));
        self
    }

    /// Build an owner-local recognizer.
    pub fn build(self) -> Rc<HoldGestureRecognizer> {
        Rc::new_cyclic(|this: &Weak<HoldGestureRecognizer>| {
            let member: Weak<dyn GestureArenaMember> = this.clone();
            HoldGestureRecognizer {
                contact: PrimaryContact::new(
                    ArenaMembership::new(self.arena, member).holding_contact(),
                ),
                allowed_devices: self.allowed_devices,
                callbacks: self.callbacks,
                announced: Cell::new(None),
            }
        })
    }
}

impl HoldGestureRecognizer {
    /// Begin construction.
    pub fn builder(arena: GestureArena) -> HoldGestureRecognizerBuilder {
        HoldGestureRecognizerBuilder {
            arena,
            allowed_devices: PointerKindSet::all(),
            callbacks: HoldCallbacks::default(),
        }
    }

    /// Claim `ended`'s `on_release` obligation before running arena cleanup,
    /// so a reentrant admission inside a rival's callback cannot overwrite
    /// `announced` and drop the release owed to the ended contact.
    fn take_announced(&self, ended: &ContactSnapshot) -> bool {
        if self.announced.get() == Some(ended.id) {
            self.announced.set(None);
            true
        } else {
            false
        }
    }

    fn deliver_release(&self, end: HoldEnd) {
        invoke_callback(
            self.callbacks.on_release.clone(),
            || {},
            |callback| {
                callback(end);
            },
        );
    }
}

impl GestureRecognizer for HoldGestureRecognizer {
    fn allowed_devices(&self) -> PointerKindSet {
        self.allowed_devices
    }

    /// A primary Down with a position in both spaces: the press that stops
    /// the motion is the hold's.
    fn takes_down(&self, down: PointerDispatch<'_>) -> Option<super::recognizer::DownTake> {
        (is_primary_down(down.local)
            && down.local.position().is_some()
            && down.global.position().is_some())
        .then_some(super::recognizer::DownTake::Press)
    }

    /// It stops a motion under the finger, which goes on from there by itself or by a scroll.
    fn gestures(&self) -> flui_foundation::PointerGestures {
        flui_foundation::PointerGestures::NONE
    }
    fn add_pointer(&self, down: PointerDispatch<'_>) {
        if self.takes_down(down).is_none() {
            return;
        }
        let (Some(local_position), Some(global_position)) =
            (down.local.position(), down.global.position())
        else {
            return;
        };
        let kind = admission_kind(down.local);
        // A hold reads no setting: it neither moves nor waits.
        let settings = GestureSettings::default();
        let arena = self.contact.arena();
        // One operation: a beaten member's failure is raised after `on_hold`,
        // which still announces the contact this hold now tracks.
        arena.run_owned_recovery(|recovery| {
            let Ok(id) = self.contact.begin_with_recovery(down, &settings, recovery) else {
                return;
            };
            let Some(snapshot) = self.contact.current().filter(|current| current.id == id) else {
                // A beaten member's callback ended the contest.
                return;
            };
            self.announced.set(Some(id));
            arena.invoke_with_recovery(FailureClass::Delivery, recovery, |_| {
                let mut notices = CallbackSequence::new();
                notices.call(self.callbacks.on_hold.clone(), |callback| {
                    callback(HoldDetails {
                        global_position,
                        local_position,
                        kind,
                        sequence: snapshot.sequence,
                    });
                });
                notices.finish();
            });
        });
    }

    fn handle_event(&self, dispatch: PointerDispatch<'_>) {
        if !dispatch
            .local
            .pointer_id()
            .is_some_and(|pointer| self.contact.tracks(pointer))
        {
            return;
        }
        match dispatch.local {
            PointerEvent::Up(_) => {
                let Some(ended) = self.contact.current() else {
                    return;
                };
                let owed = self.take_announced(&ended);
                let mut first = crate::containment::caught(|| {
                    let _ = self.contact.finish(ContactEnd::Contending);
                });
                if owed {
                    crate::containment::keep_first(
                        &mut first,
                        crate::containment::caught(|| self.deliver_release(HoldEnd::Lifted)),
                        "hold release on up",
                    );
                }
                super::callback_containment::finish_containment(first, std::thread::panicking());
            }
            PointerEvent::Cancel(_) => {
                let _ = self.cancel();
            }
            _ => {}
        }
    }

    fn cancel(&self) -> CancelOutcome {
        let Some(ended) = self.contact.current() else {
            return CancelOutcome::Idle;
        };
        let owed = self.take_announced(&ended);
        let mut first = crate::containment::caught(|| {
            let _ = self.contact.cancel();
        });
        if owed {
            crate::containment::keep_first(
                &mut first,
                crate::containment::caught(|| self.deliver_release(HoldEnd::Cancelled)),
                "hold release on cancel",
            );
        }
        super::callback_containment::finish_containment(first, std::thread::panicking());
        CancelOutcome::Cancelled
    }
}

impl GestureArenaMember for HoldGestureRecognizer {
    // A hold that wins keeps the contact until it lifts.
    fn accept_gesture(&self, _: GestureContest) {}

    fn reject_gesture(&self, contest: GestureContest) {
        if !self.contact.tracks_contest(contest) {
            return;
        }
        let Some(ended) = self.contact.current() else {
            return;
        };
        let owed = self.take_announced(&ended);
        let mut first = crate::containment::caught(|| {
            let _ = self.contact.withdraw();
        });
        if owed {
            crate::containment::keep_first(
                &mut first,
                crate::containment::caught(|| self.deliver_release(HoldEnd::Yielded)),
                "hold release on reject",
            );
        }
        super::callback_containment::finish_containment(first, std::thread::panicking());
    }
}
