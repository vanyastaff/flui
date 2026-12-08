//! Deterministic long-press: a held pointer fires the long-press deadline on
//! pumped virtual-clock frames, with **no wall-clock sleep**.
//!
//! This is the keystone the headless frame driver builds on. A [`ManualClock`]
//! drives the arena's `now()`, so a recognizer's captured down-time and its
//! deadline check both read the *virtual* timeline; advancing the clock and
//! calling `poll_deadlines()` resolves the deadline at virtual time.
//!
//! Red→green guard: before the clock-on-arena change the recognizer read
//! `Instant::now()` directly, so the virtual clock had no effect — sleep-free,
//! the deadline never fired and this test failed. After the change it fires
//! deterministically.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use flui_foundation::ManualClock;
use flui_foundation::geometry::Offset;
use flui_interaction::events::{PointerKind, make_down_event_for_id};
use flui_interaction::gesture::GestureArena;
use flui_interaction::gesture::GestureSettings;
use flui_interaction::pointer::PointerDispatch;
use flui_interaction::{
    gesture::{GestureRecognizer, LongPressGestureRecognizer},
    ids::PointerId,
};

#[test]
fn long_press_fires_on_pumped_virtual_frames_without_sleeping() {
    let clock = ManualClock::new();
    let arena = GestureArena::with_clock(std::rc::Rc::new(clock.clone()));

    let fired = Arc::new(AtomicBool::new(false));
    let in_cb = Arc::clone(&fired);
    let recognizer = LongPressGestureRecognizer::builder(arena.clone())
        .settings(GestureSettings::default().with_long_press_timeout(Duration::from_millis(500)))
        .on_long_press_start(move |_details| in_cb.store(true, Ordering::SeqCst))
        .build();

    // Pointer down captures `down_time` from the VIRTUAL clock (now = base + 0).
    let pointer = PointerId::new(std::num::NonZeroU64::new(2).expect("nonzero pointer id"));
    let event = make_down_event_for_id(pointer, Offset::new(10.0, 10.0), PointerKind::Touch)
        .expect("valid fixture sample");
    recognizer.add_pointer(PointerDispatch::at_root(&event));

    // Hold still; pump virtual frames totalling < 500ms — must NOT fire.
    for _ in 0..3 {
        clock.advance(Duration::from_millis(100));
        arena.poll_deadlines();
    }
    assert!(
        !fired.load(Ordering::SeqCst),
        "long-press must not fire before the deadline elapses (300ms < 500ms)",
    );

    // One more virtual frame crosses 500ms — fires deterministically, no sleep.
    clock.advance(Duration::from_millis(200));
    arena.poll_deadlines();
    assert!(
        fired.load(Ordering::SeqCst),
        "a held pointer past the 500ms deadline fires on the pumped frame",
    );
}
