//! A gesture that is complete while its contest is not: beside a preferred branch that is still
//! undecided, a held press, a double tap and a tap of two fingers wait for the arena, and are
//! announced once when they win, never before.

use std::{cell::RefCell, rc::Rc, time::Duration};

use flui_foundation::{ManualClock, geometry::Offset};
use flui_interaction::{
    events::{PointerKind, make_cancel_event_for_id, make_down_event_for_id, make_up_event_for_id},
    gesture::{
        DoubleTapGestureRecognizer, GestureArena, GestureArenaEntry, GestureArenaMember,
        GestureComposition, GestureContest, GestureDisposition, GestureRecognizer,
        LongPressGestureRecognizer, MultiTapCount, MultiTapGestureRecognizer,
    },
    ids::PointerId,
    pointer::PointerDispatch,
};

type Log = Rc<RefCell<Vec<&'static str>>>;

fn id(raw: u64) -> PointerId {
    PointerId::try_from(raw).expect("nonzero pointer id")
}

/// The member of the preferred branch: it decides when the test does.
struct Preferred;

impl GestureArenaMember for Preferred {
    fn accept_gesture(&self, _: GestureContest) {}
    fn reject_gesture(&self, _: GestureContest) {}
}

struct Desk {
    clock: ManualClock,
    arena: GestureArena,
    preferred: GestureArena,
    rival: Rc<Preferred>,
    rivals: RefCell<Vec<GestureArenaEntry>>,
    recognizer: Rc<dyn GestureRecognizer>,
    log: Log,
}

impl Desk {
    fn new(build: fn(GestureArena, &Log) -> Rc<dyn GestureRecognizer>) -> Self {
        let clock = ManualClock::new();
        let arena = GestureArena::binding_driven(Rc::new(clock.clone()));
        let (preferred, fallback) = arena
            .compose(GestureComposition::RequireFailure)
            .expect("two branches")
            .into_branches();
        let log = Log::default();
        Self {
            clock,
            arena,
            preferred,
            rival: Rc::new(Preferred),
            rivals: RefCell::default(),
            recognizer: build(fallback, &log),
            log,
        }
    }

    /// A Down both branches join, as a binding routes and closes it.
    fn down(&self, pointer: u64, x: f64) {
        let entry = self.preferred.add(id(pointer), &self.rival);
        entry.hold();
        self.rivals.borrow_mut().push(entry);
        let event = make_down_event_for_id(id(pointer), Offset::new(x, 0.0), PointerKind::Touch)
            .expect("a finite sample");
        self.recognizer
            .add_pointer(PointerDispatch::at_root(&event));
        self.arena.close(id(pointer));
        self.arena.drain_deferred_resolutions();
    }

    fn up(&self, pointer: u64, x: f64) {
        let event = make_up_event_for_id(id(pointer), Offset::new(x, 0.0), PointerKind::Touch)
            .expect("a finite sample");
        self.recognizer
            .handle_event(PointerDispatch::at_root(&event));
        self.arena.sweep(id(pointer));
        self.arena.drain_deferred_resolutions();
    }

    fn wait(&self, millis: u64) {
        self.clock.advance(Duration::from_millis(millis));
        self.arena.poll_deadlines();
        self.arena.drain_deferred_resolutions();
    }

    /// The preferred branch decides every contact it joined.
    fn decide(&self, disposition: GestureDisposition) {
        for entry in self.rivals.take() {
            entry.resolve(disposition);
            entry.release();
        }
        self.arena.drain_deferred_resolutions();
    }

    fn heard(&self) -> Vec<&'static str> {
        self.log.borrow().clone()
    }
}

fn note(log: &Log, word: &'static str) -> impl Fn() + 'static {
    let log = Rc::clone(log);
    move || log.borrow_mut().push(word)
}

fn long_press(arena: GestureArena, log: &Log) -> Rc<dyn GestureRecognizer> {
    let (press, start, update) = (note(log, "press"), note(log, "start"), note(log, "move"));
    let (up, end, cancel) = (note(log, "up"), note(log, "end"), note(log, "cancel"));
    LongPressGestureRecognizer::builder(arena)
        .on_long_press(press)
        .on_long_press_start(move |_| start())
        .on_long_press_move_update(move |_| update())
        .on_long_press_up(move |_| up())
        .on_long_press_end(move |_| end())
        .on_long_press_cancel(move |_| cancel())
        .build()
}

fn double_tap(arena: GestureArena, log: &Log) -> Rc<dyn GestureRecognizer> {
    let (tap, cancel) = (note(log, "tap"), note(log, "cancel"));
    DoubleTapGestureRecognizer::builder(arena)
        .on_double_tap(move |_| tap())
        .on_double_tap_cancel(move |_| cancel())
        .build()
}

fn two_finger_tap(arena: GestureArena, log: &Log) -> Rc<dyn GestureRecognizer> {
    let (tap, cancel) = (note(log, "tap"), note(log, "cancel"));
    MultiTapGestureRecognizer::builder(arena, MultiTapCount::TWO)
        .on_multi_tap(move |_| tap())
        .on_multi_tap_cancel(move |_| cancel())
        .build()
}

/// A gesture, performed up to the moment its recognizer has seen all of it.
struct Completed {
    name: &'static str,
    build: fn(GestureArena, &Log) -> Rc<dyn GestureRecognizer>,
    perform: fn(&Desk),
    announced: &'static [&'static str],
}

const COMPLETED: [Completed; 5] = [
    Completed {
        name: "a held press",
        build: long_press,
        perform: |desk| {
            desk.down(1, 0.0);
            desk.wait(700);
        },
        announced: &["press", "start"],
    },
    Completed {
        name: "a press held and released",
        build: long_press,
        perform: |desk| {
            desk.down(1, 0.0);
            desk.wait(700);
            desk.up(1, 0.0);
        },
        announced: &["press", "start", "up", "end"],
    },
    Completed {
        name: "a press released past its timeout before the poll",
        build: long_press,
        perform: |desk| {
            desk.down(1, 0.0);
            desk.clock.advance(Duration::from_millis(700));
            desk.up(1, 0.0);
        },
        announced: &["press", "start", "up", "end"],
    },
    Completed {
        name: "a double tap",
        build: double_tap,
        perform: |desk| {
            desk.down(1, 0.0);
            desk.up(1, 0.0);
            desk.wait(100);
            desk.down(2, 0.0);
            desk.up(2, 0.0);
        },
        announced: &["tap"],
    },
    Completed {
        name: "a tap of two fingers",
        build: two_finger_tap,
        perform: |desk| {
            desk.down(1, 0.0);
            desk.down(2, 80.0);
            desk.up(1, 0.0);
            desk.up(2, 80.0);
        },
        announced: &["tap"],
    },
];

/// Red-check: announce a gesture when its recognizer asks for the contact, and each row hears it
/// before the preferred branch decided.
/// ```diff
/// src/gesture/recognizers/long_press.rs
///                  self.contact.accept_with_recovery(scope);
/// +                self.deliver_start(contact.id, details);
/// ```
/// ```diff
/// src/gesture/recognizers/double_tap.rs
/// -        let decided = undecided.is_empty();
/// +        let decided = true;
/// ```
/// ```diff
/// src/gesture/recognizers/multi_tap.rs
/// -        if remaining.is_empty() {
/// +        if true {
/// ```
#[test]
fn a_completed_gesture_is_announced_once_it_wins() {
    for row in COMPLETED {
        let desk = Desk::new(row.build);
        (row.perform)(&desk);
        assert_eq!(desk.heard(), [""; 0], "{}: undecided", row.name);
        desk.decide(GestureDisposition::Rejected);
        assert_eq!(
            desk.heard(),
            row.announced,
            "{}: the preferred failed",
            row.name
        );
        desk.recognizer.cancel();
    }
}

/// Red-check: keep a completed gesture whose contest was lost, and no row hears its cancel.
/// ```diff
/// src/gesture/recognizers/long_press.rs
/// -                .map(|index| slot.remove(index))
/// +                .and_then(|_| None::<PendingLongPressUp>)
///          };
///          if let Some(PendingLongPressUp { details, .. }) = pending {
/// ```
/// ```diff
/// src/gesture/recognizers/double_tap.rs
/// -                .map(|index| slot.remove(index))
/// +                .and_then(|_| None::<PendingDoubleTap>)
///          };
///          if let Some(mut pending) = pending {
/// ```
/// ```diff
/// src/gesture/recognizers/multi_tap.rs
/// -                .map(|index| slot.remove(index))
/// +                .and_then(|_| None::<PendingMultiTap>)
///          };
///          if let Some(PendingMultiTap { entries, details }) = cancelled {
/// ```
#[test]
fn a_completed_gesture_that_loses_is_cancelled_once() {
    for row in COMPLETED {
        let desk = Desk::new(row.build);
        (row.perform)(&desk);
        desk.decide(GestureDisposition::Accepted);
        assert_eq!(desk.heard(), ["cancel"], "{}", row.name);
        assert!(desk.arena.is_empty(), "{}: no contest is left", row.name);
    }
}

/// Red-check: let `cancel` pass over the completed gestures, and their rows are announced after it.
/// ```diff
/// src/gesture/recognizers/long_press.rs
/// -        let pending = std::mem::take(&mut *self.pending_ups.borrow_mut());
/// +        let pending = Vec::<PendingLongPressUp>::new();
/// ```
/// ```diff
/// src/gesture/recognizers/double_tap.rs
/// -        let pending = std::mem::take(&mut *self.pending_completions.borrow_mut());
/// +        let pending = Vec::<PendingDoubleTap>::new();
/// ```
/// ```diff
/// src/gesture/recognizers/multi_tap.rs
/// -        let pending = std::mem::take(&mut *self.pending_completions.borrow_mut());
/// +        let pending = Vec::<PendingMultiTap>::new();
/// ```
#[test]
fn a_cancelled_recognizer_drops_the_gesture_it_completed() {
    for row in COMPLETED {
        let desk = Desk::new(row.build);
        (row.perform)(&desk);
        desk.recognizer.cancel();
        assert_eq!(desk.heard(), ["cancel"], "{}", row.name);
        desk.decide(GestureDisposition::Rejected);
        assert_eq!(desk.heard(), ["cancel"], "{}: after the win", row.name);
        assert!(desk.arena.is_empty(), "{}: no contest is left", row.name);
    }
}

/// Red-check: leave out the `Drop` of the completed gestures, and the released rows keep a member
/// in their contests.
/// ```diff
/// src/gesture/recognizers/long_press.rs
/// -        for pending in std::mem::take(self.pending_ups.get_mut()) {
/// +        for pending in Vec::<PendingLongPressUp>::new() {
/// ```
/// ```diff
/// src/gesture/recognizers/double_tap.rs
/// -        for pending in std::mem::take(self.pending_completions.get_mut()) {
/// +        for pending in Vec::<PendingDoubleTap>::new() {
/// ```
/// ```diff
/// src/gesture/recognizers/multi_tap.rs
/// -        for pending in std::mem::take(self.pending_completions.get_mut()) {
/// +        for pending in Vec::<PendingMultiTap>::new() {
/// ```
#[test]
fn a_dropped_recognizer_leaves_the_contests_of_the_gesture_it_completed() {
    for row in COMPLETED {
        let mut desk = Desk::new(row.build);
        (row.perform)(&desk);
        let members = |desk: &Desk| -> Vec<usize> {
            let rivals = desk.rivals.borrow();
            rivals
                .iter()
                .map(|rival| desk.arena.member_count(rival.pointer()))
                .collect()
        };
        assert!(
            members(&desk).iter().all(|count| *count == 2),
            "{}",
            row.name
        );
        desk.recognizer = double_tap(GestureArena::new(), &Log::default());
        assert!(
            members(&desk).iter().all(|count| *count == 1),
            "{}: only the preferred is left",
            row.name
        );
        assert_eq!(desk.heard(), [""; 0], "{}: dropped", row.name);
        desk.decide(GestureDisposition::Rejected);
        assert_eq!(desk.heard(), [""; 0], "{}: after the win", row.name);
        assert!(desk.arena.is_empty(), "{}: no contest is left", row.name);
    }
}

/// A released press that waits for its win does not keep the recognizer from the next one.
///
/// Red-check: end the waiting press with the next one's cancel, and it is never announced.
/// ```diff
/// src/gesture/recognizers/long_press.rs
///              PointerEvent::Cancel(_) => {
/// -                self.cancel_active();
/// +                self.cancel();
/// ```
#[test]
fn a_cancelled_press_leaves_the_one_that_waits() {
    let twice = Desk::new(long_press);
    twice.down(1, 0.0);
    twice.wait(700);
    twice.up(1, 0.0);
    twice.down(2, 0.0);
    twice.wait(700);
    let cancel = make_cancel_event_for_id(id(2), PointerKind::Touch);
    twice
        .recognizer
        .handle_event(PointerDispatch::at_root(&cancel));
    twice.decide(GestureDisposition::Rejected);
    assert_eq!(
        twice.heard(),
        ["cancel", "press", "start", "up", "end"],
        "the cancelled second press leaves the first one waiting"
    );
}

/// One contest of a two-contact gesture is not both, whichever is won first.
///
/// Red-check: announce on the first win, or on the second contact's win alone, and the tap is heard
/// with a finger undecided.
/// ```diff
/// src/gesture/recognizers/double_tap.rs
/// -                    if entries.is_empty() {
/// +                    if true {
/// ```
/// ```diff
/// src/gesture/recognizers/double_tap.rs
/// -                    entries.retain(|entry| entry.contest() != contest);
/// -                    if entries.is_empty() {
/// +                    let second = entries.last().map(GestureArenaEntry::contest) == Some(contest);
/// +                    entries.retain(|entry| entry.contest() != contest);
/// +                    if entries.is_empty() || second {
/// ```
/// ```diff
/// src/gesture/recognizers/multi_tap.rs
/// -                    if entries.is_empty() {
/// +                    if true {
/// ```
/// ```diff
/// src/gesture/recognizers/multi_tap.rs
/// -                    if entries.is_empty() {
/// +                    let second = entries.iter().all(|e| e.contest().pointer() <= contest.pointer());
/// +                    if entries.is_empty() || second {
/// ```
#[test]
fn a_gesture_of_two_contests_needs_both() {
    for row in COMPLETED.iter().filter(|row| row.announced == ["tap"]) {
        for held_back in [0, 1] {
            let desk = Desk::new(row.build);
            (row.perform)(&desk);
            let last = desk.rivals.borrow_mut().remove(held_back);
            desk.decide(GestureDisposition::Rejected);
            let case = format!("{}, contact {held_back}", row.name);
            assert_eq!(desk.heard(), [""; 0], "{case}: one contest is won");
            last.resolve(GestureDisposition::Rejected);
            last.release();
            desk.arena.drain_deferred_resolutions();
            assert_eq!(desk.heard(), ["tap"], "{case}: both are won");
        }
    }
}

/// A member that cancels the double tap as it loses to it, or a callback that cancels it as it is
/// announced, ends it once: cancelled while a contact is undecided, and not after the tap was heard.
///
/// Red-check: keep the second contact tracked while the verdicts are asked for, and each row hears
/// one cancel more.
/// ```diff
/// src/gesture/recognizers/double_tap.rs
/// -        let mut first = caught(|| self.contact.stop_tracking());
/// +        let mut first = FirstPanic::new();
/// @@
///          self.ask_pending(&second_entry, &mut first);
/// +        keep_first(&mut first, caught(|| self.contact.stop_tracking()), "stop tracking");
/// ```
#[test]
fn a_double_tap_cancelled_as_it_completes_ends_once() {
    type Slot = Rc<RefCell<std::rc::Weak<DoubleTapGestureRecognizer>>>;
    /// Cancels the recognizer in the slot when it loses.
    struct Canceller(Slot);
    impl GestureArenaMember for Canceller {
        fn accept_gesture(&self, _: GestureContest) {}
        fn reject_gesture(&self, _: GestureContest) {
            let recognizer = self.0.borrow().upgrade();
            if let Some(recognizer) = recognizer {
                recognizer.cancel();
            }
        }
    }

    for (rival_cancels, heard) in [(true, &["cancel"][..]), (false, &["tap"][..])] {
        let clock = ManualClock::new();
        let arena = GestureArena::binding_driven(Rc::new(clock.clone()));
        let slot = Slot::default();
        let log = Log::default();
        let (tap, cancel, tapped) = (note(&log, "tap"), note(&log, "cancel"), Rc::clone(&slot));
        let recognizer = DoubleTapGestureRecognizer::builder(arena.clone())
            .on_double_tap(move |_| {
                tap();
                let recognizer = tapped.borrow().upgrade();
                recognizer.expect("a live recognizer").cancel();
            })
            .on_double_tap_cancel(move |_| cancel())
            .build();
        *slot.borrow_mut() = Rc::downgrade(&recognizer);
        let rival = Rc::new(Canceller(slot));
        for (pointer, time) in [(1, 0), (2, 100)] {
            clock.advance(Duration::from_millis(time));
            // The rival contends for the first contact alone, so the second is won at its Down.
            if rival_cancels && pointer == 1 {
                let _ = arena.add(id(pointer), &rival);
            }
            let down = make_down_event_for_id(id(pointer), Offset::ZERO, PointerKind::Touch)
                .expect("a down");
            recognizer.add_pointer(PointerDispatch::at_root(&down));
            arena.close(id(pointer));
            arena.drain_deferred_resolutions();
            let up =
                make_up_event_for_id(id(pointer), Offset::ZERO, PointerKind::Touch).expect("an up");
            recognizer.handle_event(PointerDispatch::at_root(&up));
            arena.sweep(id(pointer));
            arena.drain_deferred_resolutions();
        }
        assert_eq!(*log.borrow(), heard, "the rival cancels: {rival_cancels}");
        assert!(arena.is_empty(), "no contest is left");
    }
}
