//! Multi-contact events preserve their public pointer identity.
use std::{cell::RefCell, rc::Rc};

use flui_foundation::geometry::Offset;
use flui_interaction::events::{
    PointerEvent, PointerKind, make_cancel_event_for_id, make_down_event_for_id,
    make_move_event_for_id, make_up_event_for_id,
};
use flui_interaction::gesture::GestureArena;
use flui_interaction::pointer::PointerDispatch;
use flui_interaction::{
    gesture::{GestureRecognizer, MultiTapGestureRecognizer},
    ids::PointerId,
};

fn contact(id: u64) -> PointerId {
    PointerId::new(std::num::NonZeroU64::new(id).expect("nonzero contact"))
}

fn pair(recognizer: &Rc<MultiTapGestureRecognizer>, a: u64, b: u64) {
    for (id, position) in [(a, Offset::new(10.0, 10.0)), (b, Offset::new(100.0, 10.0))] {
        let event = make_down_event_for_id(contact(id), position, PointerKind::Touch)
            .expect("valid fixture sample");
        recognizer.add_pointer(PointerDispatch::at_root(&event));
    }
}

fn complete(recognizer: &MultiTapGestureRecognizer, id: u64) {
    let event = make_up_event_for_id(contact(id), Offset::ZERO, PointerKind::Touch)
        .expect("valid fixture sample");
    recognizer.handle_event(PointerDispatch::at_root(&event));
}

fn released_contacts_complete_once_in_either_order() {
    for reverse in [false, true] {
        let taps = Rc::new(RefCell::new(Vec::new()));
        let captured = Rc::clone(&taps);
        let recognizer = MultiTapGestureRecognizer::builder(
            GestureArena::new(),
            flui_interaction::gesture::MultiTapCount::TWO,
        )
        .on_multi_tap(move |details| captured.borrow_mut().push(details))
        .build();
        for (a, b) in [(2, 3), (4, 5)] {
            pair(&recognizer, a, b);
            let (first, last) = if reverse { (b, a) } else { (a, b) };
            let before = taps.borrow().len();
            complete(&recognizer, first);
            assert_eq!(
                taps.borrow().len(),
                before,
                "first release cannot complete the pair"
            );
            complete(&recognizer, last);
            let taps = taps.borrow();
            assert_eq!(
                taps.len(),
                before + 1,
                "both contacts complete exactly once"
            );
            let details = taps.last().expect("delivered pair");
            assert_eq!(details.pointer_count, 2);
            assert_eq!(details.center, Offset::new(55.0, 10.0));
            assert!(details.positions.contains(&Offset::new(10.0, 10.0)));
            assert!(details.positions.contains(&Offset::new(100.0, 10.0)));
        }
    }
}

fn secondary_motion_uses_its_own_slop_origin() {
    let taps = Rc::new(RefCell::new(0));
    let captured = Rc::clone(&taps);
    let recognizer = MultiTapGestureRecognizer::builder(
        GestureArena::new(),
        flui_interaction::gesture::MultiTapCount::TWO,
    )
    .on_multi_tap(move |_| *captured.borrow_mut() += 1)
    .build();
    pair(&recognizer, 2, 3);
    let motion = make_move_event_for_id(contact(3), Offset::new(101.0, 10.0), PointerKind::Touch)
        .expect("valid fixture sample");
    recognizer.handle_event(PointerDispatch::at_root(&motion));
    complete(&recognizer, 2);
    complete(&recognizer, 3);
    assert_eq!(
        *taps.borrow(),
        1,
        "secondary motion within its own slop must keep the pair"
    );
}

fn unrelated_cancel_does_not_erase_the_pair() {
    let taps = Rc::new(RefCell::new(0));
    let captured = Rc::clone(&taps);
    let recognizer = MultiTapGestureRecognizer::builder(
        GestureArena::new(),
        flui_interaction::gesture::MultiTapCount::TWO,
    )
    .on_multi_tap(move |_| *captured.borrow_mut() += 1)
    .build();
    pair(&recognizer, 2, 3);
    let cancel = make_cancel_event_for_id(contact(9), PointerKind::Touch);
    recognizer.handle_event(PointerDispatch::at_root(&cancel));
    complete(&recognizer, 2);
    complete(&recognizer, 3);
    assert_eq!(
        *taps.borrow(),
        1,
        "untracked cancellation must not erase tracked contacts"
    );
}

fn tracked_cancel_allows_a_new_pair() {
    let taps = Rc::new(RefCell::new(0));
    let captured = Rc::clone(&taps);
    let recognizer = MultiTapGestureRecognizer::builder(
        GestureArena::new(),
        flui_interaction::gesture::MultiTapCount::TWO,
    )
    .on_multi_tap(move |_| *captured.borrow_mut() += 1)
    .build();
    pair(&recognizer, 2, 3);
    let cancel = make_cancel_event_for_id(contact(3), PointerKind::Touch);
    recognizer.handle_event(PointerDispatch::at_root(&cancel));
    complete(&recognizer, 2);
    complete(&recognizer, 3);
    assert_eq!(*taps.borrow(), 0, "cancelled pair must not complete");
    pair(&recognizer, 4, 5);
    complete(&recognizer, 4);
    complete(&recognizer, 5);
    assert_eq!(*taps.borrow(), 1, "next pair must still complete");
}

#[test]
fn multi_contact_events_keep_independent_pointer_identity() {
    let mut failures = Vec::new();
    for (name, case) in [
        (
            "release and next pair",
            released_contacts_complete_once_in_either_order as fn(),
        ),
        (
            "secondary motion",
            secondary_motion_uses_its_own_slop_origin as fn(),
        ),
        (
            "unrelated cancel",
            unrelated_cancel_does_not_erase_the_pair as fn(),
        ),
        (
            "tracked cancel recovery",
            tracked_cancel_allows_a_new_pair as fn(),
        ),
    ] {
        if let Err(payload) = std::panic::catch_unwind(case) {
            flui_foundation::panic::discard_payload(payload);
            failures.push(name);
        }
    }
    assert!(
        failures.is_empty(),
        "multi-contact cases failed: {failures:?}"
    );
}

/// Red-check: take the press of the newest contact, or of the lowest pointer id.
/// ```diff
/// src/gesture/recognizers/multi_tap.rs
///              let sequence = state.as_mut().expect("BUG: multi tap sequence admitted");
/// +            sequence.press = data.press();
/// ```
/// ```diff
/// src/gesture/recognizers/multi_tap.rs
///              let sequence = state.as_mut().expect("BUG: multi tap sequence admitted");
/// +            if sequence.contacts.keys().all(|held| pointer < *held) {
/// +                sequence.press = data.press();
/// +            }
/// ```
#[test]
fn a_tap_of_several_fingers_names_the_press_of_the_first() {
    let mint = flui_foundation::IdMint::<flui_foundation::PressId>::new();
    let taps = Rc::new(RefCell::new(Vec::new()));
    let captured = Rc::clone(&taps);
    let recognizer = MultiTapGestureRecognizer::builder(
        GestureArena::new(),
        flui_interaction::gesture::MultiTapCount::TWO,
    )
    .on_multi_tap(move |details| captured.borrow_mut().push(details.press))
    .build();
    let presses = [3, 2].map(|id| {
        let press = mint.next().expect("a fresh mint");
        let down = make_down_event_for_id(contact(id), Offset::ZERO, PointerKind::Touch);
        let Ok(PointerEvent::Down(down)) = down else {
            unreachable!("a down builder builds a down")
        };
        let down = PointerEvent::Down(down.with_press(press));
        recognizer.add_pointer(PointerDispatch::at_root(&down));
        press
    });
    complete(&recognizer, 3);
    complete(&recognizer, 2);
    assert_eq!(*taps.borrow(), [Some(presses[0])]);
}
