//! A phased touchpad pan as an arena contact (ADR-0251).
//!
//! The binding turns the packets of a precise, phased scroll sequence into the
//! `Down`, `Move`, `Up` and `Cancel` of a virtual `Trackpad` contact and
//! delivers them to the pointer targets on the hit path that declared they
//! feed a drag-family recognizer. Everything after the first sample is the
//! pointer path's own: slop, the ownership table, velocity, terminal reasons.
//!
//! A scroll target that declared its axis competes for the contact through a
//! drag recognizer of its own, registered as one more pointer target of the
//! contact's path. While the contest is open the sequence's packets are
//! buffered; the verdict either drops them (a feed won) or replays them to the
//! scroll route (a scroll target won).

use crate::containment::keep_first;
use std::{
    cell::{Cell, RefCell},
    num::NonZeroU64,
    rc::Rc,
};

use flui_foundation::geometry::{Axis, Point};
use flui_platform::input::pointer::{
    PointerButton, PointerButtons, PointerId, PointerMove, PointerPosition, PointerPress,
    PointerRelease, PointerRole, PointerSample, ScrollEvent, ScrollPhase, ScrollPrecision,
    ScrollUnit,
};

use super::{
    GestureBinding,
    hit_test_once::HitTestOnce,
    pointer_sequences::MAX_SIMULTANEOUS_POINTERS,
    scroll_sequences::{ScrollAdmission, ScrollContact, ScrollSequence},
};
use crate::{
    containment::{FirstPanic, catch, caught},
    events::{CancelReason, PointerCancel, PointerEvent, PointerKind, PointerSource},
    gesture::{DragAxis, DragGestureRecognizer, GestureRecognizer},
    ids::InputSurface,
    pointer::{HitTestEntry, HitTestResult, InteractionDispatchHandle, PointerTarget},
};

/// The top bit of a virtual contact's pointer id. Platform pointer ids are
/// opaque but small in practice (a device's contact index, a handle); this bit
/// is reserved for the contacts the binding mints itself, so the two never meet
/// in the contact table.
const VIRTUAL_POINTER_BIT: u64 = 1 << 63;

/// Who owns a contact that feeds and scroll targets compete for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Verdict {
    Pending,
    /// A scroll target won: the sequence belongs to the scroll route.
    Scroll,
    /// A feed won: the sequence belongs to its recognizer.
    Recognizer,
}

/// The contest between the feeds and the scroll targets of one sequence.
pub(super) struct Arbitration {
    verdict: Rc<Cell<Verdict>>,
    /// Number of scroll proxies admitted on `Down` that have not yet cancelled.
    remaining_proxies: Rc<Cell<usize>>,
    /// The packets since `Began`, kept while the verdict is pending.
    buffered: RefCell<Vec<ScrollEvent>>,
    /// The pointer targets standing in the contact's path for the scroll
    /// targets.
    proxies: Vec<PointerTarget>,
}

/// What a scroll packet did to the sequence's contact.
pub(super) enum ContactOutcome {
    /// The sequence has no contact: the packet belongs to the scroll route.
    None,
    /// The contact took the packet; the scroll route must not see it.
    Consumed,
    /// The contest ended in a scroll target's favour (or was never decided):
    /// the scroll route first receives these earlier packets, then the packet
    /// itself.
    Replay(Vec<ScrollEvent>),
}

impl GestureBinding {
    /// Whether `scroll` met something on `path` that could take the sequence it begins or goes on
    /// with: a scroll target, or a recognizer a touchpad's pan drags. For a host that asks of a
    /// scroll it has not delivered yet. A target that has nowhere to go counts too: only its own
    /// answer to the delivered scroll says so.
    #[must_use]
    pub fn could_claim_scroll(scroll: &ScrollEvent, path: &HitTestResult) -> bool {
        path.entries_with_scroll_targets().next().is_some()
            || (opens_contact(scroll)
                && path.path().iter().any(|entry| {
                    entry.pointer_target.as_ref().is_some_and(|target| {
                        target
                            .lane_handle()
                            .is_ok_and(|handle| handle.feeds_scroll_contacts(target))
                    })
                }))
    }

    /// Open, move or end the contact of the scroll sequence `event` belongs to.
    pub(super) fn drive_scroll_contact(
        &self,
        surface: InputSurface,
        event: &ScrollEvent,
        admission: &ScrollAdmission,
        fresh: &HitTestResult,
        first: &mut FirstPanic,
    ) -> ContactOutcome {
        match admission {
            ScrollAdmission::Active(latch) => {
                // A handler that saw the raw packet may have begun another
                // sequence: this latch is gone, and a contact stored in it
                // would never be advanced or ended.
                if !self.scrolls.is_current(surface, event.pointer, latch) {
                    return ContactOutcome::None;
                }
                let current = latch.contact.borrow().clone();
                if let Some(contact) = current {
                    // The sequence is a contact already; whatever arrives is its.
                    return self.advance_scroll_contact(surface, latch, contact, event, first);
                }
                if !opens_contact(event) {
                    return ContactOutcome::None;
                }
                let (feeds, arbitration) =
                    self.scroll_contact_path(surface, event.pointer, latch, fresh, first);
                if feeds.path().is_empty()
                    || self.close.withholds_delivery()
                    || !self.scrolls.is_current(surface, event.pointer, latch)
                {
                    if let Some(arbitration) = arbitration {
                        retire_proxies(&arbitration);
                    }
                    return ContactOutcome::None;
                }
                let Some(opened) =
                    open_scroll_contact(surface, latch, event, arbitration.clone(), |pointer| {
                        self.contacts.contains(pointer)
                    })
                else {
                    if let Some(arbitration) = arbitration {
                        retire_proxies(&arbitration);
                    }
                    return ContactOutcome::None;
                };
                let arbitration = opened.contact.arbitration.clone();
                if let Some(arbitration) = &arbitration {
                    arbitration.buffered.borrow_mut().push(*event);
                }
                *latch.contact.borrow_mut() = Some(opened.contact);
                self.send_contact_event(surface, opened.event, Some(feeds), first);
                if !self.close.withholds_delivery()
                    && let Some(arbitration) = arbitration
                    && arbitration.verdict.get() == Verdict::Pending
                    && arbitration.remaining_proxies.get() == 0
                {
                    arbitration.verdict.set(Verdict::Recognizer);
                }
                ContactOutcome::Consumed
            }
            ScrollAdmission::Terminal(Some(latch)) => {
                let Some(contact) = latch.contact.take() else {
                    return ContactOutcome::None;
                };
                if event.phase != Some(ScrollPhase::Ended) {
                    self.cancel_scroll_contact(surface, &contact, event.time, first);
                    return ContactOutcome::Consumed;
                }
                let moved = step_scroll_contact(&contact, event);
                let last = moved.map_or_else(|| contact.clone(), |moved| moved.contact);
                let Some(release) = release_event(&last, event) else {
                    self.cancel_scroll_contact(surface, &last, event.time, first);
                    return ContactOutcome::Consumed;
                };
                // The verdict is what the moves reached before the release: a
                // contest still open when the fingers lift (nobody crossed
                // slop) is the scroll targets', whichever member the sweep of
                // the release then picks.
                if last.arbitration.is_some() {
                    // A move still waiting for its frame or resampler sample
                    // may be the one that crosses slop.
                    let flushed = caught(|| {
                        self.flush_pending_input();
                    });
                    keep_first(first, flushed, "scroll-fed contact flush");
                }
                let before_release = last
                    .arbitration
                    .as_ref()
                    .map(|arbitration| arbitration.verdict.get());
                self.send_contact_event(surface, release, None, first);
                retire_contact(&last);
                match (&last.arbitration, before_release) {
                    (Some(arbitration), Some(verdict)) if verdict != Verdict::Recognizer => {
                        ContactOutcome::Replay(arbitration.buffered.take())
                    }
                    _ => {
                        self.scrolls.drop_momentum_of(surface, event.pointer);
                        ContactOutcome::Consumed
                    }
                }
            }
            ScrollAdmission::Terminal(None) | ScrollAdmission::Refused => ContactOutcome::None,
        }
    }

    /// Cancel `contacts`, whose sequences ended without a terminal packet: a
    /// lapsed or replaced latch, or a source that left.
    pub(super) fn cancel_orphaned_scroll_contacts(
        &self,
        contacts: Vec<ScrollContact>,
        time: flui_platform::EventTime,
        first: &mut FirstPanic,
    ) {
        for contact in contacts {
            if self.close.withholds_delivery() {
                retire_contact(&contact);
                continue;
            }
            self.cancel_scroll_contact(contact.surface, &contact, time, first);
        }
    }

    /// Move the live `contact` by `event` and apply what the pointer path
    /// decided about it.
    fn advance_scroll_contact(
        &self,
        surface: InputSurface,
        latch: &ScrollSequence,
        contact: ScrollContact,
        event: &ScrollEvent,
        first: &mut FirstPanic,
    ) -> ContactOutcome {
        let Some(moved) = step_scroll_contact(&contact, event) else {
            latch.contact.take();
            self.cancel_scroll_contact(surface, &contact, event.time, first);
            return ContactOutcome::Consumed;
        };
        *latch.contact.borrow_mut() = Some(moved.contact.clone());
        self.send_contact_event(surface, moved.event, None, first);
        let Some(arbitration) = &moved.contact.arbitration else {
            return ContactOutcome::Consumed;
        };
        match arbitration.verdict.get() {
            Verdict::Pending => {
                arbitration.buffered.borrow_mut().push(*event);
                ContactOutcome::Consumed
            }
            Verdict::Recognizer => ContactOutcome::Consumed,
            Verdict::Scroll => {
                // The feeds were rejected when the proxy won; the contact has
                // nothing left to carry.
                latch.contact.take();
                self.cancel_scroll_contact(surface, &moved.contact, event.time, first);
                ContactOutcome::Replay(arbitration.buffered.take())
            }
        }
    }

    /// End `contact` with a cancel and release what it holds.
    fn cancel_scroll_contact(
        &self,
        surface: InputSurface,
        contact: &ScrollContact,
        time: flui_platform::EventTime,
        first: &mut FirstPanic,
    ) {
        let cancel = PointerEvent::Cancel(PointerCancel::new(
            contact.pointer,
            time,
            CancelReason::Platform,
        ));
        self.send_contact_event(surface, cancel, None, first);
        retire_contact(contact);
    }

    /// Deliver one event of a scroll-fed contact through the pointer path.
    ///
    /// `route` is the hit path the `Down` is delivered along; the contact's
    /// later events ride the route that `Down` cached.
    fn send_contact_event(
        &self,
        surface: InputSurface,
        event: PointerEvent,
        route: Option<HitTestResult>,
        first: &mut FirstPanic,
    ) {
        let delivered = caught(|| {
            let _dispatched = self.scoped_dispatched();
            let mut incoming = FirstPanic::new();
            self.handle_pointer_event_after_signal_withdrawal(
                surface,
                &event,
                HitTestOnce::new(&mut Some(|_| {
                    crate::pointer::DownHit::ScrollFed(route.unwrap_or_default())
                })),
                &mut incoming,
            );
            incoming.resume();
        });
        keep_first(first, delivered, "scroll-fed contact dispatch");
    }

    /// The entries of `fresh` that take part in a scroll-fed contact, and the
    /// contest between them.
    ///
    /// Only pointer targets that declared they feed a recognizer, and scroll
    /// targets that declared their axis, are kept; each scroll target stands in
    /// the path as a drag recognizer's pointer target. A path with no feed has
    /// no contact (ADR-0251 §3).
    fn scroll_contact_path(
        &self,
        surface: InputSurface,
        pointer: PointerSource,
        latch: &Rc<ScrollSequence>,
        fresh: &HitTestResult,
        first: &mut FirstPanic,
    ) -> (HitTestResult, Option<Rc<Arbitration>>) {
        let mut path = HitTestResult::new();
        let Some(first_pointer) = fresh
            .path()
            .iter()
            .find_map(|entry| entry.pointer_target.as_ref())
        else {
            return (path, None);
        };
        let Ok(handle) = first_pointer.lane_handle() else {
            return (path, None);
        };
        let feeds = |entry: &HitTestEntry| {
            entry
                .pointer_target
                .as_ref()
                .filter(|target| handle.feeds_scroll_contacts(target))
                .cloned()
        };
        if !fresh.path().iter().any(|entry| feeds(entry).is_some()) {
            return (path, None);
        }
        let verdict = Rc::new(Cell::new(Verdict::Pending));
        let remaining_proxies = Rc::new(Cell::new(0usize));
        let mut proxies = Vec::new();
        for entry in fresh.path() {
            if let Some(target) = feeds(entry) {
                let mut kept = HitTestEntry::new(entry.target).pointer_target(target);
                kept.transform = entry.transform;
                path.path_mut().push(kept);
            }
            let Some(scroll) = entry.scroll_target.as_ref() else {
                continue;
            };
            if self.close.withholds_delivery() || !self.scrolls.is_current(surface, pointer, latch)
            {
                break;
            }
            let Some((axis, can_scroll)) = handle.scroll_target_axis(scroll) else {
                continue;
            };
            // A scroll target with nowhere to go sits the contest out.
            let eligible = match catch(|| can_scroll()) {
                Ok(eligible) => eligible,
                Err(failure) => {
                    keep_first(first, failure, "scroll target eligibility");
                    false
                }
            };
            // Drop the snapshotted closure under containment so a self-withdrawing
            // `can_scroll` with a panicking `Drop` does not unwind past already
            // registered proxies or clobber an earlier panic in `first`.
            keep_first(
                first,
                caught(|| drop(can_scroll)),
                "scroll target eligibility cleanup",
            );
            if self.close.withholds_delivery() || !self.scrolls.is_current(surface, pointer, latch)
            {
                break;
            }
            if !eligible {
                continue;
            }
            let Ok(proxy_handle) = scroll.owner_lane_handle() else {
                continue;
            };
            let Ok(proxy) =
                self.register_scroll_proxy(&proxy_handle, axis, &verdict, &remaining_proxies)
            else {
                continue;
            };
            proxies.push(proxy.clone());
            let mut stand_in = HitTestEntry::new(entry.target).pointer_target(proxy);
            stand_in.transform = entry.transform;
            path.path_mut().push(stand_in);
        }
        let arbitration = (!proxies.is_empty()).then(|| {
            Rc::new(Arbitration {
                verdict,
                remaining_proxies,
                buffered: RefCell::new(Vec::new()),
                proxies,
            })
        });
        (path, arbitration)
    }

    /// A pointer target feeding the drag recognizer that stands for a scroll
    /// target on `axis`: its win is the scroll target's.
    fn register_scroll_proxy(
        &self,
        handle: &InteractionDispatchHandle,
        axis: Axis,
        verdict: &Rc<Cell<Verdict>>,
        remaining_proxies: &Rc<Cell<usize>>,
    ) -> Result<PointerTarget, crate::pointer::InteractionDispatchError> {
        let axis = match axis {
            Axis::Horizontal => DragAxis::Horizontal,
            Axis::Vertical => DragAxis::Vertical,
        };
        let (won, lost) = (Rc::clone(verdict), Rc::clone(verdict));
        let remaining_on_down = Rc::clone(remaining_proxies);
        let remaining_on_cancel = Rc::clone(remaining_proxies);
        let entered = Cell::new(false);
        let cancelled = Cell::new(false);
        let recognizer = DragGestureRecognizer::builder(self.arena.arena().clone(), axis)
            .settings(self.default_profiles.provider())
            .on_down(move |_| {
                if !entered.replace(true) {
                    remaining_on_down.set(remaining_on_down.get().saturating_add(1));
                }
            })
            .on_start(move |_| {
                if won.get() == Verdict::Pending {
                    won.set(Verdict::Scroll);
                }
            })
            .on_cancel(move || {
                if cancelled.replace(true) {
                    return;
                }
                let left = remaining_on_cancel.get().saturating_sub(1);
                remaining_on_cancel.set(left);
                if left == 0 && lost.get() == Verdict::Pending {
                    lost.set(Verdict::Recognizer);
                }
            })
            .build();
        handle.register_pointer(move |dispatch| {
            if matches!(dispatch.local, PointerEvent::Down(_)) {
                recognizer.add_pointer(dispatch);
            } else {
                recognizer.handle_event(dispatch);
            }
        })
    }
}

/// Release the proxy targets each drained contact registered, isolating
/// failures per contact so every remaining proxy still unregisters.
pub(super) fn retire_contacts(contacts: Vec<ScrollContact>, first: &mut FirstPanic) {
    for contact in contacts {
        keep_first(
            first,
            caught(|| retire_contact(&contact)),
            "scroll proxy retirement",
        );
        keep_first(first, caught(|| drop(contact)), "scroll contact drop");
    }
}

/// Release the proxy targets a contact registered.
pub(super) fn retire_contact(contact: &ScrollContact) {
    if let Some(arbitration) = &contact.arbitration {
        retire_proxies(arbitration);
    }
}

fn retire_proxies(arbitration: &Arbitration) {
    let mut failure = FirstPanic::new();
    for proxy in &arbitration.proxies {
        // Retire directly in the proxy's lane so cleanup still succeeds when
        // close() or cancel_active_pointers() runs outside lane.enter().
        keep_first(
            &mut failure,
            caught(|| {
                proxy.retire_proxy();
            }),
            "scroll proxy unregister",
        );
    }
    failure.resume();
}

struct OpenedContact {
    contact: ScrollContact,
    event: PointerEvent,
}

/// Whether `event` starts a pan a drag recognizer may take: the fingers
/// touched down on a precise surface.
fn opens_contact(event: &ScrollEvent) -> bool {
    event.phase == Some(ScrollPhase::Began) && event.precision == ScrollPrecision::Precise
}

fn open_scroll_contact(
    surface: InputSurface,
    latch: &ScrollSequence,
    event: &ScrollEvent,
    arbitration: Option<Rc<Arbitration>>,
    in_use: impl Fn(PointerId) -> bool,
) -> Option<OpenedContact> {
    // The latch's own id, stepped past any live contact that already holds it.
    let id = (0..=MAX_SIMULTANEOUS_POINTERS as u64).find_map(|step| {
        let candidate = NonZeroU64::new(latch.id.get().wrapping_add(step) | VIRTUAL_POINTER_BIT)?;
        let candidate = PointerId::new(candidate);
        (!in_use(candidate)).then_some(candidate)
    })?;
    let pointer = PointerSource::new(id, PointerKind::Trackpad).with_role(PointerRole::Primary);
    let at = event.position.get();
    let contact = ScrollContact {
        surface,
        pointer,
        position: at,
        arbitration,
    };
    let sample = PointerSample::new(event.time, event.position);
    Some(OpenedContact {
        contact,
        event: PointerEvent::Down(PointerPress::new(
            pointer,
            PointerButton::PRIMARY,
            PointerButtons::NONE,
            sample,
        )),
    })
}

fn release_event(contact: &ScrollContact, event: &ScrollEvent) -> Option<PointerEvent> {
    let position = PointerPosition::try_new(contact.position).ok()?;
    Some(PointerEvent::Up(PointerRelease::new(
        contact.pointer,
        PointerButton::PRIMARY,
        PointerButtons::only(PointerButton::PRIMARY),
        PointerSample::new(event.time, position),
    )))
}

/// The contact after `event`'s displacement, and the `Move` that says so.
fn step_scroll_contact(contact: &ScrollContact, event: &ScrollEvent) -> Option<OpenedContact> {
    // The fingers move opposite to the scroll offset's growth.
    let (dx, dy) = if event.delta.unit() == ScrollUnit::Pixels {
        (-event.delta.x(), -event.delta.y())
    } else {
        (0.0, 0.0)
    };
    let at = Point::new(contact.position.x + dx, contact.position.y + dy);
    let position = PointerPosition::try_new(at).ok()?;
    let moved = ScrollContact {
        position: at,
        ..contact.clone()
    };
    Some(OpenedContact {
        event: PointerEvent::Move(PointerMove::new(
            moved.pointer,
            PointerButtons::only(PointerButton::PRIMARY),
            PointerSample::new(event.time, position),
        )),
        contact: moved,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::close::CloseMode;
    use crate::events::{PointerEvent, make_scroll_event};
    use crate::ids::InputSurface;
    use crate::pointer::{EventPropagation, InteractionLane, RenderId};
    use flui_foundation::geometry::Offset;
    use flui_platform::EventTime;
    use flui_platform::input::pointer::{DeviceId, ScrollPrecision};

    fn phased_pan(phase: ScrollPhase, dy: f64, nanos: u64) -> PointerEvent {
        let PointerEvent::Scroll(mut scroll) =
            make_scroll_event(Offset::new(50.0, 60.0), Offset::new(0.0, dy)).expect("scroll")
        else {
            unreachable!()
        };
        scroll.pointer.device = Some(DeviceId::try_from(9_u64).expect("device"));
        scroll.phase = Some(phase);
        scroll.precision = ScrollPrecision::Precise;
        scroll.time = EventTime::from_nanos(nanos);
        PointerEvent::Scroll(scroll)
    }

    #[test]
    fn drain_and_preserving_close_retire_scroll_proxies_from_lane_and_restore_sequence() {
        for mode in [0_u8, 1, 2, 3] {
            let lane = InteractionLane::try_new().expect("lane");
            let handle = lane.dispatch_handle();
            let binding = GestureBinding::new();
            let drag =
                DragGestureRecognizer::builder(binding.arena().clone(), DragAxis::Horizontal)
                    .on_start(|_| {})
                    .build();
            let path = lane.enter(|| {
                let mut set = crate::gesture::RecognizerSet::default();
                set.attach(&drag);
                let ptr = handle
                    .register_pointer(move |d| set.dispatch(d))
                    .expect("ptr");
                handle
                    .declare_scroll_contact_feed(ptr.clone())
                    .expect("feed");
                let scroll = handle
                    .register_scroll(|_| EventPropagation::Stop)
                    .expect("scroll");
                handle
                    .declare_scroll_target_axis(scroll.clone(), Axis::Vertical, || true)
                    .expect("axis");
                let mut hit = HitTestResult::new();
                hit.add(
                    HitTestEntry::new(RenderId::new(1))
                        .pointer_target(ptr)
                        .scroll_target(scroll),
                );
                hit
            });
            let baseline_targets = lane.pointer_target_count();
            assert_eq!(baseline_targets, 1);

            let surface = if mode == 3 {
                binding.embed_surface().expect("embedded surface")
            } else {
                InputSurface::Window
            };
            lane.enter(|| {
                let _ = binding.dispatch_pointer_on(
                    surface,
                    &phased_pan(ScrollPhase::Began, 0.0, 1),
                    |_| path.clone(),
                );
                let _ = binding.dispatch_pointer_on(
                    surface,
                    &phased_pan(ScrollPhase::Changed, 2.0, 2),
                    |_| path.clone(),
                );
            });
            assert_eq!(
                lane.pointer_target_count(),
                baseline_targets + 1,
                "precondition: scroll arbitration proxy must be registered in InteractionLane"
            );

            match mode {
                0 => binding.cancel_active_pointers(),
                1 => binding.cancel_all_pointer_sequences(),
                2 => binding.close_with_mode(CloseMode::PreservingFailure),
                _ => {
                    let InputSurface::Embedded(id) = surface else {
                        unreachable!("embed_surface returns InputSurface::Embedded")
                    };
                    lane.enter(|| {
                        binding.withdraw_surface(id);
                    });
                    assert_eq!(
                        binding.arena().dispatched_sequence(),
                        None,
                        "withdraw_surface cancelling an orphaned scroll contact must restore dispatched_sequence"
                    );
                }
            }
            assert_eq!(
                lane.pointer_target_count(),
                baseline_targets,
                "mode {mode}: proxy target must be retired from InteractionLane"
            );
        }
    }

    #[test]
    fn terminal_scroll_observer_close_retires_scroll_proxies_from_lane() {
        let lane = InteractionLane::try_new().expect("lane");
        let handle = lane.dispatch_handle();
        let binding = Rc::new(GestureBinding::new());
        let drag = DragGestureRecognizer::builder(binding.arena().clone(), DragAxis::Horizontal)
            .on_start(|_| {})
            .build();
        let scroll_hits = Rc::new(Cell::new(0_u32));
        let path = lane.enter(|| {
            let mut set = crate::gesture::RecognizerSet::default();
            set.attach(&drag);
            let binding_cb = Rc::clone(&binding);
            let ptr = handle
                .register_pointer(move |d| {
                    if matches!(
                        d.local,
                        PointerEvent::Scroll(s) if s.phase == Some(ScrollPhase::Ended)
                    ) {
                        binding_cb.close_with_mode(CloseMode::PreservingFailure);
                    } else {
                        set.dispatch(d);
                    }
                })
                .expect("ptr");
            handle
                .declare_scroll_contact_feed(ptr.clone())
                .expect("feed");
            let scroll_hits_cb = Rc::clone(&scroll_hits);
            let scroll = handle
                .register_scroll(move |_| {
                    scroll_hits_cb.set(scroll_hits_cb.get() + 1);
                    EventPropagation::Stop
                })
                .expect("scroll");
            handle
                .declare_scroll_target_axis(scroll.clone(), Axis::Vertical, || true)
                .expect("axis");
            let mut hit = HitTestResult::new();
            hit.add(
                HitTestEntry::new(RenderId::new(1))
                    .pointer_target(ptr)
                    .scroll_target(scroll),
            );
            hit
        });
        let baseline_targets = lane.pointer_target_count();
        assert_eq!(baseline_targets, 1);

        lane.enter(|| {
            binding.handle_pointer_event(&phased_pan(ScrollPhase::Began, 0.0, 1), |_| path.clone());
            binding
                .handle_pointer_event(&phased_pan(ScrollPhase::Changed, 2.0, 2), |_| path.clone());
        });
        assert_eq!(
            lane.pointer_target_count(),
            baseline_targets + 1,
            "precondition: scroll arbitration proxy must be registered in InteractionLane"
        );

        lane.enter(|| {
            binding.handle_pointer_event(&phased_pan(ScrollPhase::Ended, 0.0, 3), |_| path.clone());
        });
        assert_eq!(
            lane.pointer_target_count(),
            baseline_targets,
            "terminal scroll early return on withholds_delivery must retire arbitration proxy"
        );
        assert_eq!(
            scroll_hits.get(),
            0,
            "scroll target must not run once raw observer closed the binding"
        );
    }

    #[test]
    fn panicking_scroll_hit_test_and_can_scroll_reentrancy_retire_proxies() {
        // Subcase 1: Panicking `hit_test_fn` during `ScrollPhase::Ended` must retire arbitration
        // proxies from `InteractionLane` rather than leaking them.
        {
            let lane = InteractionLane::try_new().expect("lane");
            let handle = lane.dispatch_handle();
            let binding = GestureBinding::new();
            let drag =
                DragGestureRecognizer::builder(binding.arena().clone(), DragAxis::Horizontal)
                    .on_start(|_| {})
                    .build();
            let path = lane.enter(|| {
                let mut set = crate::gesture::RecognizerSet::default();
                set.attach(&drag);
                let ptr = handle
                    .register_pointer(move |d| set.dispatch(d))
                    .expect("ptr");
                handle
                    .declare_scroll_contact_feed(ptr.clone())
                    .expect("feed");
                let scroll = handle
                    .register_scroll(|_| EventPropagation::Stop)
                    .expect("scroll");
                handle
                    .declare_scroll_target_axis(scroll.clone(), Axis::Vertical, || true)
                    .expect("axis");
                let mut hit = HitTestResult::new();
                hit.add(
                    HitTestEntry::new(RenderId::new(1))
                        .pointer_target(ptr)
                        .scroll_target(scroll),
                );
                hit
            });
            let baseline = lane.pointer_target_count();
            lane.enter(|| {
                binding.handle_pointer_event(&phased_pan(ScrollPhase::Began, 0.0, 1), |_| {
                    path.clone()
                });
                binding.handle_pointer_event(&phased_pan(ScrollPhase::Changed, 2.0, 2), |_| {
                    path.clone()
                });
                assert_eq!(lane.pointer_target_count(), baseline + 1);
                let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    binding.handle_pointer_event(&phased_pan(ScrollPhase::Ended, 0.0, 3), |_| {
                        panic!("scroll-end-hit-panic");
                    });
                }));
                assert!(failed.is_err());
            });
            assert_eq!(
                lane.pointer_target_count(),
                baseline,
                "panicking hit_test_fn on ScrollPhase::Ended must retire scroll arbitration proxy"
            );

            // Subcase 1b: Panicking `hit_test_fn` on a replacing `ScrollPhase::Began` must cancel
            // and retire orphaned scroll contacts and their proxies too.
            lane.enter(|| {
                binding.handle_pointer_event(&phased_pan(ScrollPhase::Began, 0.0, 10), |_| {
                    path.clone()
                });
                binding.handle_pointer_event(&phased_pan(ScrollPhase::Changed, 2.0, 11), |_| {
                    path.clone()
                });
                assert_eq!(lane.pointer_target_count(), baseline + 1);
                let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    binding.handle_pointer_event(&phased_pan(ScrollPhase::Began, 0.0, 12), |_| {
                        panic!("scroll-began-orphan-hit-panic");
                    });
                }));
                assert!(failed.is_err());
            });
            assert_eq!(
                lane.pointer_target_count(),
                baseline,
                "panicking hit_test_fn on replacing ScrollPhase::Began must retire orphaned proxy"
            );
            assert_eq!(binding.active_pointer_count(), 0);
        }

        // Subcase 2: With 3 scroll targets on `hit`, target 1 registers a proxy into `arbitration`,
        // target 2 closes the binding in `can_scroll()`, and target 3's `can_scroll()` must be
        // skipped by `break` while `drive_scroll_contact` retires target 1's proxy immediately.
        {
            let lane = InteractionLane::try_new().expect("lane");
            let handle = lane.dispatch_handle();
            let binding = Rc::new(GestureBinding::new());
            let drag =
                DragGestureRecognizer::builder(binding.arena().clone(), DragAxis::Horizontal)
                    .on_start(|_| {})
                    .build();
            let third_called = Rc::new(Cell::new(false));
            let third_cb = Rc::clone(&third_called);
            let path = lane.enter(|| {
                let mut set = crate::gesture::RecognizerSet::default();
                set.attach(&drag);
                let ptr = handle
                    .register_pointer(move |d| set.dispatch(d))
                    .expect("ptr");
                handle
                    .declare_scroll_contact_feed(ptr.clone())
                    .expect("feed");
                let s1 = handle
                    .register_scroll(|_| EventPropagation::Stop)
                    .expect("s1");
                handle
                    .declare_scroll_target_axis(s1.clone(), Axis::Vertical, || true)
                    .expect("axis 1");
                let s2 = handle
                    .register_scroll(|_| EventPropagation::Stop)
                    .expect("s2");
                let binding_cb = Rc::clone(&binding);
                handle
                    .declare_scroll_target_axis(s2.clone(), Axis::Vertical, move || {
                        binding_cb.close_with_mode(CloseMode::PreservingFailure);
                        true
                    })
                    .expect("axis 2");
                let s3 = handle
                    .register_scroll(|_| EventPropagation::Stop)
                    .expect("s3");
                handle
                    .declare_scroll_target_axis(s3.clone(), Axis::Vertical, move || {
                        third_cb.set(true);
                        true
                    })
                    .expect("axis 3");
                let mut hit = HitTestResult::new();
                hit.add(
                    HitTestEntry::new(RenderId::new(1))
                        .pointer_target(ptr)
                        .scroll_target(s1),
                );
                hit.add(HitTestEntry::new(RenderId::new(2)).scroll_target(s2));
                hit.add(HitTestEntry::new(RenderId::new(3)).scroll_target(s3));
                hit
            });
            let baseline = lane.pointer_target_count();
            lane.enter(|| {
                binding.handle_pointer_event(&phased_pan(ScrollPhase::Began, 0.0, 1), |_| {
                    path.clone()
                });
            });
            assert!(
                !third_called.get(),
                "scroll_contact_path must stop consulting later scroll targets after close"
            );
            assert_eq!(
                lane.pointer_target_count(),
                baseline,
                "drive_scroll_contact must retire earlier registered proxy after can_scroll() closed binding"
            );
        }

        // Subcase 3: Target 1 registers a proxy and target 2's `can_scroll()` reentrantly replaces
        // the scroll latch without closing -> `!is_current` retires target 1's proxy immediately.
        {
            let lane = InteractionLane::try_new().expect("lane");
            let handle = lane.dispatch_handle();
            let binding = Rc::new(GestureBinding::new());
            let drag =
                DragGestureRecognizer::builder(binding.arena().clone(), DragAxis::Horizontal)
                    .on_start(|_| {})
                    .build();
            let replaced = Rc::new(Cell::new(false));
            let replaced_cb = Rc::clone(&replaced);
            let third_called = Rc::new(Cell::new(false));
            let third_cb = Rc::clone(&third_called);
            let path = lane.enter(|| {
                let mut set = crate::gesture::RecognizerSet::default();
                set.attach(&drag);
                let ptr = handle
                    .register_pointer(move |d| set.dispatch(d))
                    .expect("ptr");
                handle
                    .declare_scroll_contact_feed(ptr.clone())
                    .expect("feed");
                let s1 = handle
                    .register_scroll(|_| EventPropagation::Stop)
                    .expect("s1");
                handle
                    .declare_scroll_target_axis(s1.clone(), Axis::Vertical, || true)
                    .expect("axis 1");
                let s2 = handle
                    .register_scroll(|_| EventPropagation::Stop)
                    .expect("s2");
                let binding_cb = Rc::clone(&binding);
                handle
                    .declare_scroll_target_axis(s2.clone(), Axis::Vertical, move || {
                        if !replaced_cb.replace(true) {
                            binding_cb.handle_pointer_event(
                                &phased_pan(ScrollPhase::Began, 0.0, 2),
                                |_| HitTestResult::new(),
                            );
                        }
                        false
                    })
                    .expect("axis 2");
                let s3 = handle
                    .register_scroll(|_| EventPropagation::Stop)
                    .expect("s3");
                handle
                    .declare_scroll_target_axis(s3.clone(), Axis::Vertical, move || {
                        third_cb.set(true);
                        true
                    })
                    .expect("axis 3");
                let mut hit = HitTestResult::new();
                hit.add(
                    HitTestEntry::new(RenderId::new(1))
                        .pointer_target(ptr)
                        .scroll_target(s1),
                );
                hit.add(HitTestEntry::new(RenderId::new(2)).scroll_target(s2));
                hit.add(HitTestEntry::new(RenderId::new(3)).scroll_target(s3));
                hit
            });
            let baseline = lane.pointer_target_count();
            lane.enter(|| {
                binding.handle_pointer_event(&phased_pan(ScrollPhase::Began, 0.0, 1), |_| {
                    path.clone()
                });
            });
            assert!(replaced.get());
            assert!(
                !third_called.get(),
                "scroll_contact_path must stop consulting later scroll targets after latch replacement"
            );
            assert_eq!(
                lane.pointer_target_count(),
                baseline,
                "drive_scroll_contact must retire earlier proxy when can_scroll() replaced the latch"
            );
        }

        // Subcase 4: Target 1 registers a proxy and target 2's `can_scroll()` withdraws its own
        // axis declaration, panics with a first panic, and its closure capture panics on `Drop` ->
        // `can_scroll` drop stays contained behind first panic and target 1's proxy is retired.
        {
            struct DropBomb(&'static str);
            impl Drop for DropBomb {
                fn drop(&mut self) {
                    panic!("{}", self.0);
                }
            }
            let lane = InteractionLane::try_new().expect("lane");
            let handle = lane.dispatch_handle();
            let binding = GestureBinding::new();
            let drag =
                DragGestureRecognizer::builder(binding.arena().clone(), DragAxis::Horizontal)
                    .on_start(|_| {})
                    .build();
            let path = lane.enter(|| {
                let mut set = crate::gesture::RecognizerSet::default();
                set.attach(&drag);
                let ptr = handle
                    .register_pointer(move |d| set.dispatch(d))
                    .expect("ptr");
                handle
                    .declare_scroll_contact_feed(ptr.clone())
                    .expect("feed");
                let s1 = handle
                    .register_scroll(|_| EventPropagation::Stop)
                    .expect("s1");
                handle
                    .declare_scroll_target_axis(s1.clone(), Axis::Vertical, || true)
                    .expect("axis 1");
                let s2 = handle
                    .register_scroll(|_| EventPropagation::Stop)
                    .expect("s2");
                let s2_cb = s2.clone();
                let h_cb = handle.clone();
                let bomb = DropBomb("can-scroll-drop-second");
                handle
                    .declare_scroll_target_axis(s2.clone(), Axis::Vertical, move || {
                        let _ = &bomb;
                        let _ = h_cb.withdraw_scroll_target_axis(s2_cb.clone());
                        panic!("can-scroll-call-first");
                    })
                    .expect("axis 2");
                let mut hit = HitTestResult::new();
                hit.add(
                    HitTestEntry::new(RenderId::new(1))
                        .pointer_target(ptr)
                        .scroll_target(s1),
                );
                hit.add(HitTestEntry::new(RenderId::new(2)).scroll_target(s2));
                hit
            });
            let baseline = lane.pointer_target_count();
            let failed = lane.enter(|| {
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    binding.handle_pointer_event(&phased_pan(ScrollPhase::Began, 0.0, 1), |_| {
                        path.clone()
                    });
                }))
            });
            let err = failed.expect_err("first can_scroll call panic must propagate");
            assert_eq!(
                flui_foundation::panic::payload_text(err.as_ref()),
                Some("can-scroll-call-first"),
                "panicking drop of self-withdrawing can_scroll must not clobber call panic"
            );
            binding.cancel_all_pointer_sequences();
            assert_eq!(
                lane.pointer_target_count(),
                baseline,
                "contained can_scroll drop must not leak earlier registered scroll proxy"
            );
        }
    }
}
