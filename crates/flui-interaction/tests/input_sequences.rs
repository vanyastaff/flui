//! Input sequence identity through the public binding (ADR-0207 §4): the
//! binding mints one id per contact, latch and contactless source, and never
//! reissues one.

use rustc_hash::FxHashSet;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::geometry::Offset;
use flui_foundation::{IdExhausted, InputSequenceId};
use flui_interaction::events::{
    PointerButtons, PointerEvent, PointerKind, make_down_event_for_id, make_move_event_for_id,
    make_scroll_event, make_up_event_for_id,
};
use flui_interaction::haptics::HapticsHost;
use flui_interaction::{
    binding::{ContactlessSource, GestureBinding},
    gesture::{DragAxis, DragGestureRecognizer, GestureRecognizer as _, ScrollLatchEnd},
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

/// A move the frame held back and a cancel the binding owes name their own contact, and a hover
/// flushed with them names none; nothing is named once the binding is done.
///
/// Red-check: deliver the held moves without naming their contact, and they carry no sequence;
/// leave the scope out of the focus loss, and the last contact stays named after it.
#[test]
fn a_delivery_outside_its_event_names_its_own_contact() {
    let lane = InteractionLane::try_new().expect("lane");
    for (resampled, ended) in [
        (false, "focus loss"),
        (true, "focus loss"),
        (false, "surface"),
    ] {
        let binding = GestureBinding::new();
        if resampled {
            binding
                .set_resampling_enabled(true)
                .expect("no contact is down");
        }
        let heard = Heard::default();
        lane.enter(|| {
            let path = recording_path(&lane, &binding, &heard);
            let surface = if ended == "surface" {
                binding.embed_surface().expect("a surface")
            } else {
                InputSurface::Window
            };
            let send = |event: &PointerEvent| {
                binding
                    .dispatch_pointer_on(surface, event, |_| path.clone())
                    .sequence()
            };
            let first = send(&down(1));
            let second = send(&down(2));
            assert!(first.is_some() && second.is_some() && first != second);
            heard.borrow_mut().clear();

            send(&moved(1));
            send(&moved(2));
            let mut hover =
                make_move_event_for_id(pointer(3), Offset::new(5.0, 5.0), PointerKind::Mouse)
                    .expect("a finite sample");
            if let PointerEvent::Move(motion) = &mut hover {
                motion.buttons = PointerButtons::NONE;
            }
            send(&hover);
            if resampled {
                binding.flush_pending_input();
            } else {
                binding.flush_pending_moves();
            }
            let mut moves = heard.take();
            moves.sort_unstable();
            let mut expected = [("hover", None), ("move", first), ("move", second)];
            expected.sort_unstable();
            assert_eq!(moves, expected, "resampled: {resampled}");
            assert_eq!(
                binding.arena().dispatched_sequence(),
                None,
                "after the flush"
            );

            match surface {
                InputSurface::Embedded(embedded) => binding.withdraw_surface(embedded),
                _ => binding.cancel_active_pointers(),
            }
            let mut cancels = heard.take();
            cancels.sort_unstable();
            let mut expected = [("cancel", first), ("cancel", second)];
            expected.sort_unstable();
            assert_eq!(cancels, expected, "{ended}");
            assert_eq!(binding.arena().dispatched_sequence(), None, "after {ended}");
        });
    }
}

/// A drag that a focus loss or a pause ended leaves no hold on hover: the next press of the same
/// pointer, over nothing that competes for it, does not freeze it.
///
/// Red-check: keep the arena's record of who moves past the pause, and the next press freezes hover.
#[test]
fn a_press_after_an_interrupted_drag_does_not_freeze_hover() {
    let ends: [(&str, fn(&GestureBinding)); 2] = [
        ("focus loss", GestureBinding::cancel_active_pointers),
        ("pause", GestureBinding::cancel_all_pointer_sequences),
    ];
    for (name, end) in ends {
        let binding = GestureBinding::new();
        let lane = InteractionLane::try_new().expect("lane");
        let drag =
            DragGestureRecognizer::builder(binding.arena().clone(), DragAxis::Horizontal).build();
        lane.enter(|| {
            let fed = Rc::clone(&drag);
            let target = lane
                .dispatch_handle()
                .register_pointer(move |dispatch| {
                    if matches!(dispatch.local, PointerEvent::Down(_)) {
                        fed.add_pointer(dispatch);
                    } else {
                        fed.handle_event(dispatch);
                    }
                })
                .expect("a pointer target");
            let mut path = HitTestResult::new();
            path.add(HitTestEntry::new(RenderId::new(1)).pointer_target(target));
            let press = make_down_event_for_id(pointer(1), Offset::ZERO, PointerKind::Mouse)
                .expect("a finite sample");
            binding.handle_pointer_event(&press, |_| path.clone());
            let motion =
                make_move_event_for_id(pointer(1), Offset::new(60.0, 0.0), PointerKind::Mouse)
                    .expect("a finite sample");
            binding.handle_pointer_event(&motion, |_| path.clone());
            binding.flush_pending_moves();
            assert!(binding.is_hover_frozen(), "{name}: the drag holds hover");
            end(&binding);
            assert!(!binding.is_hover_frozen(), "{name}: the drag is over");
            binding.handle_pointer_event(&press, |_| HitTestResult::new());
            assert!(!binding.is_hover_frozen(), "{name}: the next press");
        });
    }
}
