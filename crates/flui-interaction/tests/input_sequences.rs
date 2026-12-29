//! Input sequence identity through the public binding (ADR-0207 §4): the
//! binding mints one id per contact, latch and contactless source, and never
//! reissues one.

use rustc_hash::FxHashSet;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::geometry::Offset;
use flui_foundation::{IdExhausted, InputSequenceId};
use flui_interaction::events::{
    PointerEvent, PointerKind, make_down_event_for_id, make_move_event_for_id, make_scroll_event,
    make_up_event_for_id,
};
use flui_interaction::haptics::HapticsHost;
use flui_interaction::{
    binding::{ContactlessSource, GestureBinding},
    gesture::ScrollLatchEnd,
    ids::{InputSurface, PointerId},
    pointer::{EventPropagation, HitTestEntry, HitTestResult, InteractionLane, RenderId},
};
use flui_platform::haptics::{HapticRequest, HapticTiming};
use flui_platform::input::pointer::{DeviceId, ScrollPhase};
use flui_platform::testing::FakeHaptics;
use flui_platform::{HapticFeedback, haptics::PlatformHaptics};
use static_assertions::assert_impl_all;

assert_impl_all!(InputSequenceId: Copy, Send, Sync, Ord, std::hash::Hash);

fn pointer(id: u64) -> PointerId {
    PointerId::try_from(id).expect("nonzero pointer id")
}

fn down(id: u64) -> PointerEvent {
    make_down_event_for_id(pointer(id), Offset::ZERO, PointerKind::Touch).expect("down")
}

fn moved(id: u64) -> PointerEvent {
    make_move_event_for_id(pointer(id), Offset::new(3.0, 0.0), PointerKind::Touch).expect("move")
}

fn up(id: u64) -> PointerEvent {
    make_up_event_for_id(pointer(id), Offset::new(3.0, 0.0), PointerKind::Touch).expect("up")
}

fn wheel(phase: ScrollPhase) -> PointerEvent {
    let PointerEvent::Scroll(mut scroll) =
        make_scroll_event(Offset::ZERO, Offset::new(0.0, 10.0)).expect("finite wheel")
    else {
        unreachable!("a scroll helper builds a scroll")
    };
    scroll.phase = Some(phase);
    PointerEvent::Scroll(scroll)
}

fn send(binding: &GestureBinding, event: &PointerEvent) -> Option<InputSequenceId> {
    binding
        .dispatch_pointer_on(InputSurface::Window, event, |_| HitTestResult::new())
        .sequence()
}

#[test]
fn a_contact_carries_one_sequence_from_down_to_up() {
    let binding = GestureBinding::new();
    let first = send(&binding, &down(1)).expect("a Down starts a sequence");
    assert_eq!(send(&binding, &moved(1)), Some(first));
    assert_eq!(send(&binding, &up(1)), Some(first));

    // The platform reuses the pointer id; the binding does not reuse the sequence.
    let second = send(&binding, &down(1)).expect("a reused pointer starts a new sequence");
    assert_ne!(first, second);
    let other = send(&binding, &down(2)).expect("a second finger starts its own");
    assert_ne!(other, second);

    // Another device reusing the contact's pointer id is refused, and belongs
    // to no sequence.
    let PointerEvent::Move(mut foreign) = moved(1) else {
        unreachable!("a move helper builds a move")
    };
    foreign.pointer = foreign
        .pointer
        .with_device(DeviceId::try_from(7_u64).expect("nonzero device"));
    assert_eq!(send(&binding, &PointerEvent::Move(foreign)), None);

    assert_eq!(send(&binding, &up(1)), Some(second));
    assert_eq!(send(&binding, &up(2)), Some(other));

    // A hover belongs to no sequence.
    let hover =
        make_move_event_for_id(pointer(9), Offset::ZERO, PointerKind::Mouse).expect("hover");
    assert_eq!(send(&binding, &hover), None);
}

#[test]
fn a_wheel_latch_carries_one_sequence_until_it_ends() {
    let binding = GestureBinding::new();
    let latch = send(&binding, &wheel(ScrollPhase::Began)).expect("a wheel burst is a sequence");
    assert_eq!(send(&binding, &wheel(ScrollPhase::Changed)), Some(latch));
    assert_eq!(send(&binding, &wheel(ScrollPhase::Ended)), Some(latch));
    let next = send(&binding, &wheel(ScrollPhase::Began)).expect("the next burst");
    assert_ne!(next, latch);
}

#[test]
fn contactless_sequences_get_binding_minted_devices() {
    let binding = GestureBinding::new();
    let contact = send(&binding, &down(1)).expect("contact");
    let mut seen = FxHashSet::from_iter([contact]);
    for (source, device) in [
        (ContactlessSource::Assistive, DeviceId::ASSISTIVE),
        (ContactlessSource::Programmatic, DeviceId::PROGRAMMATIC),
        (ContactlessSource::AutoScroll, DeviceId::PROGRAMMATIC),
        (ContactlessSource::Keyboard, DeviceId::KEYBOARD),
    ] {
        let sequence = binding
            .begin_contactless(source)
            .expect("a fresh binding has ids to issue");
        assert_eq!(
            sequence.device, device,
            "{source:?} runs on its reserved device"
        );
        assert!(sequence.device.is_reserved());
        assert!(
            seen.insert(sequence.id),
            "{source:?} reused {:?}",
            sequence.id
        );
    }
    // Contacts and contactless sources draw from the binding's one mint.
    let later = send(&binding, &down(2)).expect("contact");
    assert!(seen.insert(later));
}

#[test]
fn an_exhausted_binding_refuses_new_sequences_permanently() {
    let binding = GestureBinding::new().with_sequences_after(u64::MAX - 1);
    let last = send(&binding, &down(1)).expect("one id remains");
    assert_eq!(last.get(), u64::MAX);
    assert_eq!(send(&binding, &up(1)), Some(last));
    for id in [2, 3] {
        assert_eq!(
            send(&binding, &down(id)),
            None,
            "an exhausted binding refused the contact"
        );
        assert_eq!(binding.active_pointer_count(), 0);
    }
    assert_eq!(send(&binding, &wheel(ScrollPhase::Began)), None);
    assert_eq!(
        binding.begin_contactless(ContactlessSource::Assistive),
        Err(IdExhausted)
    );
}

/// A first click no first-click box holds is refused before it takes anything: at the
/// simultaneous-contact cap (32) it evicts no live contact, and it spends no sequence
/// identity.
#[test]
fn a_refused_first_click_takes_no_contact_room_and_no_sequence() {
    let binding = GestureBinding::new();
    let mut last = None;
    for id in 1..=32 {
        last = send(&binding, &down(id));
    }
    let last = last.expect("every contact up to the cap is admitted");
    assert_eq!(binding.active_pointer_count(), 32);

    let PointerEvent::Down(press) =
        make_down_event_for_id(pointer(100), Offset::ZERO, PointerKind::Mouse).expect("down")
    else {
        unreachable!("a down helper builds a down")
    };
    let first_click = PointerEvent::Down(press.with_first_click());
    assert_eq!(
        send(&binding, &first_click),
        None,
        "a hit path with no first-click box refuses the first click"
    );
    assert_eq!(
        binding.active_pointer_count(),
        32,
        "the refused first click evicted no contact"
    );
    assert!(
        send(&binding, &up(1)).is_some(),
        "the oldest contact is still live"
    );
    let next = send(&binding, &down(200)).expect("room for a contact again");
    assert_eq!(
        next.get(),
        last.get() + 1,
        "the refused first click spent no sequence identity"
    );
}

#[test]
fn a_wheel_under_a_held_button_belongs_to_its_latch() {
    let lane = InteractionLane::try_new().expect("lane");
    let handle = lane.dispatch_handle();
    let binding = GestureBinding::new();
    let arena = binding.arena().clone();
    let seen = Rc::new(Cell::new(None));
    lane.enter(|| {
        let record = Rc::clone(&seen);
        let target = handle
            .register_scroll(move |_| {
                record.set(Some((
                    arena.dispatched_sequence(),
                    arena.dispatched_latch_end(),
                )));
                EventPropagation::Stop
            })
            .expect("scroll consumer");
        let mut path = HitTestResult::new();
        path.add(HitTestEntry::new(RenderId::new(1)).scroll_target(target));

        let press = make_down_event_for_id(pointer(1), Offset::ZERO, PointerKind::Mouse)
            .expect("mouse down");
        let contact = send(&binding, &press).expect("the press is a contact");
        let PointerEvent::Scroll(scroll) =
            make_scroll_event(Offset::ZERO, Offset::new(0.0, 10.0)).expect("finite wheel")
        else {
            unreachable!("a scroll helper builds a scroll")
        };
        assert_eq!(
            scroll.pointer.id,
            pointer(1),
            "the wheel shares the held pointer"
        );
        let latch = binding
            .dispatch_pointer_on(InputSurface::Window, &PointerEvent::Scroll(scroll), |_| {
                path.clone()
            })
            .sequence()
            .expect("a wheel burst is a sequence");
        assert_ne!(latch, contact, "the wheel opened its own latch");
        let (consumed, end) = seen.get().expect("the consumer took the packet");
        assert_eq!(
            consumed,
            Some(latch),
            "the consumer names the latch, not the contact"
        );
        assert!(
            matches!(end, Some(ScrollLatchEnd::IdleAt(_))),
            "the consumer learns when the latch lapses, got {end:?}"
        );
        let release =
            make_up_event_for_id(pointer(1), Offset::ZERO, PointerKind::Mouse).expect("mouse up");
        assert_eq!(send(&binding, &release), Some(contact));
    });
}

#[test]
fn haptics_requested_in_a_contactless_dispatch_carry_its_sequence() {
    let binding = GestureBinding::new();
    let fake = Rc::new(FakeHaptics::new());
    let actuator: Rc<dyn PlatformHaptics> = fake.clone();
    let host = HapticsHost::builder(&binding, move || Some(Rc::clone(&actuator))).build();
    let haptics = host.handle();
    let action = binding
        .begin_contactless(ContactlessSource::Assistive)
        .expect("an id to issue");
    let request = HapticRequest::new(HapticTiming::Immediate);
    binding.dispatch_contactless(action.id, || {
        let _ = haptics.perform(HapticFeedback::SelectionClick, request);
    });
    let _ = haptics.perform(HapticFeedback::SelectionClick, request);
    let tagged: Vec<_> = fake
        .calls()
        .iter()
        .map(|call| call.request.sequence)
        .collect();
    assert_eq!(tagged, [Some(action.id), None]);
}

#[test]
fn flushed_contact_move_publishes_sequence_and_cancel_restores_it() {
    use std::cell::RefCell;

    let lane = InteractionLane::try_new().expect("lane");
    let handle = lane.dispatch_handle();
    let binding = GestureBinding::new();
    let arena = binding.arena().clone();
    let seen = Rc::new(RefCell::new(
        Vec::<(&'static str, Option<InputSequenceId>)>::new(),
    ));

    let path = lane.enter(|| {
        let log = Rc::clone(&seen);
        let arena_for_cb = arena.clone();
        let target = handle
            .register_pointer(move |dispatch| {
                let kind = match dispatch.local {
                    PointerEvent::Down(_) => "down",
                    PointerEvent::Move(_) => "move",
                    PointerEvent::Cancel(_) => "cancel",
                    _ => "other",
                };
                log.borrow_mut()
                    .push((kind, arena_for_cb.dispatched_sequence()));
            })
            .expect("target");
        let mut hit = HitTestResult::new();
        hit.add(HitTestEntry::new(RenderId::new(1)).pointer_target(target));
        hit
    });

    lane.enter(|| {
        let seq = binding
            .dispatch_pointer_on(InputSurface::Window, &down(1), |_| path.clone())
            .sequence()
            .expect("down sequence");
        let _ = binding.dispatch_pointer_on(InputSurface::Window, &moved(1), |_| path.clone());
        binding.flush_pending_moves();
        assert_eq!(
            *seen.borrow(),
            [("down", Some(seq)), ("move", Some(seq))],
            "flushed contact moves must publish the contact's InputSequenceId"
        );

        binding.cancel_active_pointers();
        assert_eq!(
            arena.dispatched_sequence(),
            None,
            "cancel_active_pointers must restore dispatched_sequence to None after returning"
        );
    });
}

#[test]
fn abandon_all_clears_motion_latch_for_reused_pointer_id() {
    use flui_interaction::gesture::{DragAxis, DragGestureRecognizer, RecognizerSet};

    let lane = InteractionLane::try_new().expect("lane");
    let handle = lane.dispatch_handle();
    let binding = GestureBinding::new();
    let arena = binding.arena().clone();

    let drag = DragGestureRecognizer::builder(arena, DragAxis::Horizontal)
        .on_start(|_| {})
        .build();
    let mut set = RecognizerSet::default();
    set.attach(&drag);

    let drag_path = lane.enter(|| {
        let target = handle
            .register_pointer(move |dispatch| set.dispatch(dispatch))
            .expect("drag target");
        let mut hit = HitTestResult::new();
        hit.add(HitTestEntry::new(RenderId::new(1)).pointer_target(target));
        hit
    });

    let p = pointer(1);
    lane.enter(|| {
        let press =
            make_down_event_for_id(p, Offset::ZERO, PointerKind::Mouse).expect("mouse down");
        let slide =
            make_move_event_for_id(p, Offset::new(40.0, 0.0), PointerKind::Mouse).expect("move");
        binding.handle_pointer_event(&press, |_| drag_path.clone());
        binding.handle_pointer_event(&slide, |_| drag_path.clone());
        binding.flush_pending_moves();
        binding.drain_deferred_arena_resolutions();
        assert!(
            binding.is_hover_frozen(),
            "precondition: active horizontal drag latches motion and freezes hover"
        );

        // Lifecycle pause abandons all pointer sequences.
        binding.cancel_all_pointer_sequences();

        // Next click reuses PointerId(1) on empty background with no recognizers.
        binding.handle_pointer_event(&press, |_| HitTestResult::new());
        assert!(
            !binding.is_hover_frozen(),
            "a stale motion latch from an abandoned sequence must not freeze hover on a reused pointer id"
        );
    });
}

#[test]
fn arm_down_does_not_close_reentrantly_replaced_contacts_arena() {
    use flui_interaction::gesture::{GestureArenaMember, GestureContest, GestureDisposition};

    struct PassiveMember;
    impl GestureArenaMember for PassiveMember {
        fn accept_gesture(&self, _contest: GestureContest) {}
        fn reject_gesture(&self, _contest: GestureContest) {}
    }

    let lane = InteractionLane::try_new().expect("lane");
    let handle = lane.dispatch_handle();
    let binding = Rc::new(GestureBinding::new());
    let arena = binding.arena().clone();
    let first_down_seen = Rc::new(Cell::new(false));
    let replacement_entry = Rc::new(std::cell::RefCell::new(None));

    let path = lane.enter(|| {
        let binding_cb = Rc::clone(&binding);
        let arena_cb = arena.clone();
        let first = Rc::clone(&first_down_seen);
        let held_entry = Rc::clone(&replacement_entry);
        let target = handle
            .register_pointer(move |dispatch| {
                if matches!(dispatch.local, PointerEvent::Down(_)) && !first.replace(true) {
                    // End the outer contact reentrantly during its own Down and open
                    // a fresh arena entry on the same pointer id: the outer arm_down
                    // must not close this fresh contest when it unwinds to step 7.
                    binding_cb.cancel_active_pointers();
                    let member = Rc::new(PassiveMember);
                    let entry = arena_cb.add(pointer(1), &member);
                    assert!(
                        arena_cb.is_open(pointer(1)),
                        "fresh arena contest must start open"
                    );
                    *held_entry.borrow_mut() = Some(entry);
                }
            })
            .expect("target");
        let mut hit = HitTestResult::new();
        hit.add(HitTestEntry::new(RenderId::new(1)).pointer_target(target));
        hit
    });

    lane.enter(|| {
        binding.handle_pointer_event(&down(1), |_| path.clone());
    });
    assert!(
        arena.is_open(pointer(1)),
        "outer arm_down must not close a fresh arena contest opened after its contact ended"
    );
    if let Some(entry) = replacement_entry.borrow_mut().take() {
        entry.resolve(GestureDisposition::Rejected);
    }
    assert_eq!(
        arena.dispatched_sequence(),
        None,
        "dispatched sequence must stay clean after reentrant cancel_active_pointers"
    );
}

#[test]
fn arm_down_cleans_up_reentrantly_replaced_contact_under_old_sequence() {
    use flui_interaction::gesture::{GestureArenaMember, GestureContest};

    struct SequenceSpy {
        arena: flui_interaction::gesture::GestureArena,
        binding: Rc<GestureBinding>,
        cancel_outer: bool,
        observed_reject_seq: Rc<Cell<Option<InputSequenceId>>>,
    }
    impl GestureArenaMember for SequenceSpy {
        fn accept_gesture(&self, _: GestureContest) {}
        fn reject_gesture(&self, _: GestureContest) {
            self.observed_reject_seq
                .set(self.arena.dispatched_sequence());
            if self.cancel_outer {
                self.binding.cancel_active_pointers();
            }
        }
    }

    for cancel_outer in [false, true] {
        let lane = InteractionLane::try_new().expect("lane");
        let handle = lane.dispatch_handle();
        let binding = Rc::new(GestureBinding::new());
        let arena = binding.arena().clone();
        let observed_reject_seq = Rc::new(Cell::new(None));
        let outer_down_heard = Rc::new(Cell::new(0_usize));
        let inner_seq = Rc::new(Cell::new(None));

        let spy = Rc::new(SequenceSpy {
            arena: arena.clone(),
            binding: Rc::clone(&binding),
            cancel_outer,
            observed_reject_seq: Rc::clone(&observed_reject_seq),
        });
        let (inner_path, outer_path) = lane.enter(|| {
            let arena_cb = arena.clone();
            let spy_cb = Rc::clone(&spy);
            let inner_entry_hold = std::cell::RefCell::new(None);
            let inner_target = handle
                .register_pointer(move |dispatch| {
                    if matches!(dispatch.local, PointerEvent::Down(_)) {
                        *inner_entry_hold.borrow_mut() = Some(arena_cb.add(pointer(1), &spy_cb));
                    }
                })
                .expect("inner target");
            let mut inner = HitTestResult::new();
            inner.add(HitTestEntry::new(RenderId::new(1)).pointer_target(inner_target));

            let heard = Rc::clone(&outer_down_heard);
            let outer_target = handle
                .register_pointer(move |dispatch| {
                    if matches!(dispatch.local, PointerEvent::Down(_)) {
                        heard.set(heard.get() + 1);
                    }
                })
                .expect("outer target");
            let mut outer = HitTestResult::new();
            outer.add(HitTestEntry::new(RenderId::new(2)).pointer_target(outer_target));
            (inner, outer)
        });

        lane.enter(|| {
            let binding_cb = Rc::clone(&binding);
            let inner_seq_cb = Rc::clone(&inner_seq);
            let inner_path_cb = inner_path.clone();
            let _ = binding.dispatch_pointer_on(InputSurface::Window, &down(1), |_| {
                // Reentrantly admit an older contact on pointer(1) during the
                // outer Down's hit test so `self.contacts.admit` returns `Some(replaced)`.
                let outcome =
                    binding_cb.dispatch_pointer_on(InputSurface::Window, &down(1), |_| {
                        inner_path_cb.clone()
                    });
                inner_seq_cb.set(outcome.sequence());
                outer_path.clone()
            });
        });

        assert_eq!(
            observed_reject_seq.get(),
            inner_seq.get(),
            "replaced contact's arena abandonment must run under the replaced contact's own sequence"
        );
        if cancel_outer {
            assert_eq!(
                outer_down_heard.get(),
                0,
                "if replaced-contact cleanup cancels the incoming contact, arm_down must not deliver Down to step 3"
            );
        } else {
            assert_eq!(outer_down_heard.get(), 1);
        }
        assert_eq!(arena.dispatched_sequence(), None);
    }
}

#[test]
fn supersede_on_refused_first_click_does_not_leak_old_sequence() {
    let binding = GestureBinding::new();
    let old_seq = send(&binding, &down(1)).expect("old contact sequence");

    let PointerEvent::Down(press) = down(1) else {
        unreachable!()
    };
    let outcome = binding.dispatch_pointer_on(
        InputSurface::Window,
        &PointerEvent::Down(press.with_first_click()),
        |_| HitTestResult::new(),
    );
    assert_eq!(
        outcome.sequence(),
        None,
        "a refused first-click Down that superseded an old contact must not report the old sequence {old_seq:?}"
    );
}

type Heard = Rc<RefCell<Vec<(&'static str, Option<InputSequenceId>)>>>;

/// A path whose one target records each event with the sequence the arena names during it.
fn recording_path(
    lane: &InteractionLane,
    binding: &GestureBinding,
    heard: &Heard,
) -> HitTestResult {
    let (log, arena) = (Rc::clone(heard), binding.arena().clone());
    let target = lane
        .dispatch_handle()
        .register_pointer(move |dispatch| {
            let kind = match dispatch.local {
                PointerEvent::Down(_) => "down",
                PointerEvent::Move(motion) if motion.buttons.is_empty() => "hover",
                PointerEvent::Move(_) => "move",
                PointerEvent::Cancel(_) => "cancel",
                _ => "other",
            };
            log.borrow_mut().push((kind, arena.dispatched_sequence()));
        })
        .expect("a pointer target");
    let mut path = HitTestResult::new();
    path.add(HitTestEntry::new(RenderId::new(1)).pointer_target(target));
    path
}

/// A press that a callback of the same Down made for its pointer ends as any contact another one
/// takes the place of: its target hears a cancel, under its own sequence, and the Down that made it
/// goes on.
///
/// Red-check: only drop the route the nested press left, and its target never hears the cancel.
/// ```diff
/// src/binding/down_arm.rs
/// -        if let Some(replaced) = replaced {
/// +        if let Some(replaced) = replaced.filter(|_| false) {
/// ```
#[test]
fn a_press_made_while_the_pointer_goes_down_is_cancelled() {
    let lane = InteractionLane::try_new().expect("lane");
    let binding = GestureBinding::new();
    let (inner, outer) = (Heard::default(), Heard::default());
    lane.enter(|| {
        let nested = recording_path(&lane, &binding, &inner);
        let path = recording_path(&lane, &binding, &outer);
        let first = Cell::new(None);
        let second = binding
            .dispatch_pointer_on(InputSurface::Window, &down(1), |_| {
                first.set(
                    binding
                        .dispatch_pointer_on(InputSurface::Window, &down(1), |_| nested.clone())
                        .sequence(),
                );
                path.clone()
            })
            .sequence();
        let first = first.get();
        assert!(first.is_some() && second.is_some() && first != second);
        assert_eq!(inner.take(), [("down", first), ("cancel", first)]);
        assert_eq!(outer.take(), [("down", second)]);
        binding.handle_pointer_event(&up(1), |_| HitTestResult::new());
        assert_eq!(inner.take(), []);
        assert_eq!(outer.take(), [("other", second)]);
        assert!(binding.arena().is_empty(), "both contests are over");
    });
}
