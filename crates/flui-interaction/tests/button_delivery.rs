//! Button edges preserve the chronological contact route around queued movement.

use std::{cell::RefCell, rc::Rc};

use flui_foundation::MonotonicClock as _;
use flui_interaction::{
    binding::GestureBinding,
    pointer::{HitTestEntry, HitTestResult, InteractionLane, RenderId},
};
use flui_platform::{
    EventTime,
    input::pointer::{
        ButtonChange, DeviceId, PointerButton, PointerButtons, PointerEvent, PointerId,
        PointerKind, PointerMove, PointerPosition, PointerPress, PointerRelease, PointerRole,
        PointerSample, PointerSource,
    },
};

#[test]
fn queued_move_precedes_button_edges_without_restarting_the_contact() {
    assert_button_contacts(PointerKind::Mouse, false, false, false);
}

#[test]
fn resampled_move_precedes_button_edges_without_restarting_the_contact() {
    for kind in [PointerKind::Mouse, PointerKind::Touch] {
        assert_button_contacts(kind, false, false, true);
    }
}

#[test]
fn queued_move_failure_still_delivers_button_edge_and_preserves_first_failure() {
    for (resampling, edge_panics) in [(false, false), (false, true), (true, false), (true, true)] {
        assert_button_contacts(PointerKind::Mouse, true, edge_panics, resampling);
    }
}

fn assert_button_contacts(
    kind: PointerKind,
    move_panics: bool,
    edge_panics: bool,
    resampling: bool,
) {
    let lane = InteractionLane::try_new().expect("owner lane");
    let clock = Rc::new(flui_foundation::ManualClock::new());
    let binding = GestureBinding::with_clock(clock.clone());
    binding
        .set_resampling_enabled(resampling)
        .expect("no active contact");
    let observed = Rc::new(RefCell::new(Vec::new()));
    let log = Rc::clone(&observed);
    lane.enter(|| {
        let target = lane
            .dispatch_handle()
            .register_pointer(move |dispatch| {
                let record = match dispatch.local {
                    PointerEvent::Down(event) => (
                        "down",
                        event.sample.time.as_nanos(),
                        event.buttons(),
                        Vec::new(),
                    ),
                    // A frame that puts a finger elsewhere measured nothing.
                    PointerEvent::Move(event) if event.is_repeat() => return,
                    PointerEvent::Move(event) => (
                        "move",
                        event.current().time.as_nanos(),
                        event.buttons,
                        event
                            .coalesced()
                            .iter()
                            .map(|sample| sample.time.as_nanos())
                            .collect(),
                    ),
                    PointerEvent::ButtonChange(ButtonChange::Pressed(event)) => (
                        "press",
                        event.sample.time.as_nanos(),
                        event.buttons(),
                        Vec::new(),
                    ),
                    PointerEvent::ButtonChange(ButtonChange::Released(event)) => (
                        "release",
                        event.sample.time.as_nanos(),
                        event.buttons(),
                        Vec::new(),
                    ),
                    PointerEvent::Up(event) => (
                        "up",
                        event.sample.time.as_nanos(),
                        event.buttons(),
                        Vec::new(),
                    ),
                    _ => return,
                };
                let failing_move = move_panics && record.0 == "move" && record.1 == 10_000_000;
                let failing_edge = edge_panics && record.0 == "press" && record.1 == 20_000_000;
                log.borrow_mut().push(record);
                assert!(!failing_move, "older movement failure");
                assert!(!failing_edge, "later button failure");
            })
            .expect("register listener route");
        let route = |_| {
            let mut path = HitTestResult::new();
            path.add(HitTestEntry::new(RenderId::new(1)).pointer_target(target.clone()));
            path
        };
        let primary = PointerButtons::only(PointerButton::PRIMARY);
        let both = primary.with(PointerButton::SECONDARY);
        for (identity, base) in [(1, 0), (2, 40)] {
            observed.borrow_mut().clear();
            let pointer = PointerSource::new(
                PointerId::try_from(identity).expect("nonzero contact"),
                kind,
            )
            .with_device(DeviceId::try_from(1).expect("nonzero hardware"))
            .with_role(PointerRole::Primary);
            let sample = |millis| {
                PointerSample::new(
                    EventTime::from_nanos((base + millis) * 1_000_000),
                    PointerPosition::try_new(flui_foundation::geometry::Point::new(
                        millis as f64,
                        0.0,
                    ))
                    .expect("finite coordinate"),
                )
            };
            binding.handle_pointer_event(
                &PointerEvent::Down(PointerPress::new(
                    pointer,
                    PointerButton::PRIMARY,
                    primary,
                    sample(0),
                )),
                route,
            );
            binding.handle_pointer_event(
                &PointerEvent::Move(
                    PointerMove::new(pointer, primary, sample(10)).with_coalesced(vec![sample(5)]),
                ),
                route,
            );
            assert_eq!(
                observed.borrow().len(),
                1,
                "the movement awaits frame delivery"
            );
            let edge = flui_foundation::panic::catch(|| {
                binding.handle_pointer_event(
                    &PointerEvent::ButtonChange(ButtonChange::Pressed(PointerPress::new(
                        pointer,
                        PointerButton::SECONDARY,
                        both,
                        sample(20),
                    ))),
                    route,
                );
            });
            if move_panics && base == 0 {
                let payload = edge
                    .expect_err("the earlier movement failure leaves dispatch after edge delivery");
                assert_eq!(
                    payload.payload().downcast_ref::<&str>(),
                    Some(&"older movement failure")
                );
            } else {
                edge.expect("healthy button edge");
            }
            assert_eq!(
                binding.active_pointer_count(),
                1,
                "another button does not create or finish a contact"
            );
            // A frame after the edge owes nothing of a movement that came before it.
            binding.flush_pending_moves_at(clock.now());
            assert_eq!(
                &*observed.borrow(),
                &[
                    ("down", base * 1_000_000, primary, vec![]),
                    (
                        "move",
                        (base + 10) * 1_000_000,
                        primary,
                        vec![(base + 5) * 1_000_000]
                    ),
                    ("press", (base + 20) * 1_000_000, both, vec![]),
                ],
                "an edge cannot overtake the earlier movement or rewrite its samples/buttons"
            );
            binding.handle_pointer_event(
                &PointerEvent::ButtonChange(ButtonChange::Released(PointerRelease::new(
                    pointer,
                    PointerButton::SECONDARY,
                    primary,
                    sample(25),
                ))),
                route,
            );
            assert_eq!(binding.active_pointer_count(), 1);
            binding.handle_pointer_event(
                &PointerEvent::Move(
                    PointerMove::new(pointer, primary, sample(28)).with_coalesced(vec![sample(26)]),
                ),
                route,
            );
            binding.handle_pointer_event(
                &PointerEvent::Up(PointerRelease::new(
                    pointer,
                    PointerButton::PRIMARY,
                    PointerButtons::NONE,
                    sample(30),
                )),
                route,
            );
            clock.advance(std::time::Duration::from_millis(40));
            let now = clock.now();
            binding.flush_pending_moves_at(now);
            assert_eq!(binding.active_pointer_count(), 0);
            assert_eq!(
                &observed.borrow()[3..],
                &[
                    ("release", (base + 25) * 1_000_000, primary, vec![]),
                    (
                        "move",
                        (base + 28) * 1_000_000,
                        primary,
                        vec![(base + 26) * 1_000_000]
                    ),
                    ("up", (base + 30) * 1_000_000, PointerButtons::NONE, vec![]),
                ],
                "the terminal event leaves no queued movement debt"
            );
        }
    });
}
