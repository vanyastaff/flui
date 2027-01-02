//! What the source of a lifted drag hears, over the orders UIKit's signals come in.

use std::cell::RefCell;

use flui_foundation::IdMint;
use flui_platform::transfer::drag::OsDragEnd;
use flui_platform::transfer::{
    DropConclusion, RepresentationIndex, TransferActions, TransferError, TransferLimits,
};

use super::super::session::tests::own_drag;
use super::*;

/// What one source heard.
#[derive(Clone, Copy, Debug, PartialEq)]
enum SourceEvent {
    Began,
    Ended(OsDragEnd),
}

type Log = Rc<RefCell<Vec<SourceEvent>>>;

#[derive(Clone, Copy, Debug)]
enum Signal {
    Lift,
    Begin,
    Return,
    Release,
    End(Option<TransferActions>),
    Retire,
}

const COPY: Option<TransferActions> = Some(TransferActions::COPY);
const COPIED: SourceEvent = SourceEvent::Ended(OsDragEnd::Dropped(TransferActions::COPY));
const CANCELLED: SourceEvent = SourceEvent::Ended(OsDragEnd::Cancelled);

fn press(session: u8) -> PressId {
    let mint = IdMint::<PressId>::new();
    (0..session)
        .filter_map(|_| mint.next().ok())
        .last()
        .expect("a session is numbered from one")
}

/// The host's side: it tells what it is handed with no borrow held.
fn signal(lifts: &RefCell<Lifts<u8>>, session: u8, signal: Signal) -> Option<Log> {
    match signal {
        Signal::Lift => {
            let log = Log::default();
            let (began, ended) = (Rc::clone(&log), Rc::clone(&log));
            let end = Box::new(move |end| ended.borrow_mut().push(SourceEvent::Ended(end)));
            let drag = Rc::new(own_drag(end));
            let begin = Box::new(move || began.borrow_mut().push(SourceEvent::Began));
            let over = lifts.borrow_mut().asked(&session);
            for lift in over {
                lift.drag.abandon();
            }
            lifts
                .borrow_mut()
                .lifted(session, Some(press(session)), drag, Some(begin));
            return Some(log);
        }
        Signal::Begin => {
            let hook = lifts.borrow_mut().on_session_started(&session);
            if let Some(hook) = hook {
                hook();
            }
        }
        Signal::Return => {
            let gone = lifts.borrow_mut().returned(&session);
            if let Some(lift) = gone {
                lift.drag.abandon();
            }
        }
        Signal::Release => {
            let gone = lifts.borrow_mut().released(press(session));
            if let Some(lift) = gone {
                lift.drag.abandon();
            }
        }
        Signal::End(action) => {
            let gone = lifts.borrow_mut().ended(&session);
            if let Some(lift) = gone {
                lift.drag.session_ended(action);
            }
        }
        Signal::Retire => {
            let gone = lifts.borrow_mut().retire();
            for lift in gone {
                lift.drag.abandon();
            }
        }
    }
    None
}

#[test]
fn a_lift_is_a_drag_once_it_began() {
    use Signal::{Begin, End, Release, Retire, Return};
    let cases: [(&[Signal], &[SourceEvent]); 11] = [
        (&[Begin, End(COPY)], &[SourceEvent::Began, COPIED]),
        (&[Begin, End(None)], &[SourceEvent::Began, CANCELLED]),
        (&[Return], &[CANCELLED]),
        // The animation of a lift that began may still report the start it came from.
        (&[Begin, Return], &[SourceEvent::Began]),
        (&[Begin, Return, End(COPY)], &[SourceEvent::Began, COPIED]),
        (&[End(None)], &[CANCELLED]),
        (&[Release], &[CANCELLED]),
        // The finger that UIKit took: its release elsewhere is not one of the lift.
        (&[Begin, Release, End(COPY)], &[SourceEvent::Began, COPIED]),
        (&[Release, Return, End(None)], &[CANCELLED]),
        (&[Begin, Retire], &[SourceEvent::Began, CANCELLED]),
        (&[Retire], &[CANCELLED]),
    ];
    for (signals, heard) in cases {
        let lifts = RefCell::default();
        let log = signal(&lifts, 1, Signal::Lift).expect("lifted");
        for one in signals {
            signal(&lifts, 1, *one);
        }
        assert_eq!(*log.borrow(), heard, "{signals:?}");
    }
}

/// Every order of four signals after the lift, then the window going.
#[test]
fn each_hook_is_called_at_most_once_and_the_end_always() {
    const ALL: [Signal; 7] = [
        Signal::Lift,
        Signal::Begin,
        Signal::Return,
        Signal::Release,
        Signal::End(COPY),
        Signal::End(None),
        Signal::Retire,
    ];
    for order in 0..ALL.len().pow(4) {
        let lifts = RefCell::default();
        let mut logs = vec![signal(&lifts, 1, Signal::Lift).expect("lifted")];
        let signals = [1, 7, 49, 343].map(|place| ALL[order / place % ALL.len()]);
        for one in signals {
            logs.extend(signal(&lifts, 1, one));
        }
        signal(&lifts, 1, Signal::Retire);
        for log in logs {
            let source_events = log.borrow();
            let shape = matches!(
                source_events[..],
                [SourceEvent::Ended(_)] | [SourceEvent::Began, SourceEvent::Ended(_)]
            );
            assert!(shape, "{signals:?}: {source_events:?}");
        }
    }
}

#[test]
fn a_second_lift_ends_one_that_never_began_and_no_drag_under_way() {
    let lifts = RefCell::default();
    let carried = signal(&lifts, 1, Signal::Lift).expect("lifted");
    signal(&lifts, 1, Signal::Begin);
    let dropped = signal(&lifts, 2, Signal::Lift).expect("lifted");
    let third = signal(&lifts, 3, Signal::Lift).expect("lifted");
    assert_eq!(*dropped.borrow(), [CANCELLED]);
    signal(&lifts, 3, Signal::Begin);
    signal(&lifts, 1, Signal::End(COPY));
    assert_eq!(*carried.borrow(), [SourceEvent::Began, COPIED]);
    assert_eq!(*third.borrow(), [SourceEvent::Began], "still carried");
}

#[test]
fn a_drop_on_a_window_of_the_application_is_concluded_after_the_session_ended() {
    let lifts = RefCell::default();
    let log = signal(&lifts, 1, Signal::Lift).expect("lifted");
    signal(&lifts, 1, Signal::Begin);
    let target = Rc::clone(&lifts.borrow().0[0].drag);
    target.dropped_here(TransferActions::MOVE);
    signal(&lifts, 1, Signal::End(Some(TransferActions::MOVE)));
    signal(&lifts, 1, Signal::Retire);
    assert_eq!(
        *log.borrow(),
        [SourceEvent::Began],
        "the target still reads"
    );
    target.concluded(DropConclusion::Taken);
    let moved = SourceEvent::Ended(OsDragEnd::Dropped(TransferActions::MOVE));
    assert_eq!(*log.borrow(), [SourceEvent::Began, moved]);
}

/// UIKit asks again without a word of the lift it dropped, and is given nothing: the first is over.
#[test]
fn a_lift_that_came_to_nothing_ends_at_the_next_question() {
    let lifts = RefCell::default();
    let dropped = signal(&lifts, 1, Signal::Lift).expect("lifted");
    let over = lifts.borrow_mut().asked(&2);
    for lift in over {
        lift.drag.abandon();
    }
    assert_eq!(*dropped.borrow(), [CANCELLED]);
}

#[test]
fn a_finger_that_came_up_ends_its_own_lift_alone() {
    let lifts = RefCell::default();
    let log = signal(&lifts, 1, Signal::Lift).expect("lifted");
    signal(&lifts, 2, Signal::Release);
    assert_eq!(*log.borrow(), []);
    signal(&lifts, 1, Signal::Release);
    assert_eq!(*log.borrow(), [CANCELLED]);
}

/// The window closes on the drop that emptied it, before UIKit ends the session.
#[test]
fn a_move_whose_target_has_the_data_stays_one_as_the_window_goes() {
    let lifts = RefCell::default();
    let log = signal(&lifts, 1, Signal::Lift).expect("lifted");
    signal(&lifts, 1, Signal::Begin);
    let target = Rc::clone(&lifts.borrow().0[0].drag);
    target.dropped_here(TransferActions::MOVE);
    target.concluded(DropConclusion::Taken);
    signal(&lifts, 1, Signal::Retire);
    let moved = SourceEvent::Ended(OsDragEnd::Dropped(TransferActions::MOVE));
    assert_eq!(*log.borrow(), [SourceEvent::Began, moved]);
}

/// UIKit says that the drop went as it was last answered, though the window took nothing.
#[test]
fn a_drop_no_target_took_ends_cancelled() {
    let lifts = RefCell::default();
    let log = signal(&lifts, 1, Signal::Lift).expect("lifted");
    signal(&lifts, 1, Signal::Begin);
    let missed = Rc::clone(&lifts.borrow().0[0].drag);
    missed.missed_here();
    signal(&lifts, 1, Signal::End(Some(TransferActions::MOVE)));
    assert_eq!(*log.borrow(), [SourceEvent::Began, CANCELLED]);
}

/// The source's window closes while the target of another window still reads the data.
#[test]
fn a_target_reads_on_after_the_window_of_the_source_went() {
    for (conclusion, end) in [
        (
            Some(DropConclusion::Taken),
            OsDragEnd::Dropped(TransferActions::MOVE),
        ),
        (Some(DropConclusion::Failed), OsDragEnd::Cancelled),
        // The target went without a word.
        (None, OsDragEnd::Cancelled),
    ] {
        let lifts = RefCell::default();
        let log = signal(&lifts, 1, Signal::Lift).expect("lifted");
        signal(&lifts, 1, Signal::Begin);
        let target = Rc::clone(&lifts.borrow().0[0].drag);
        target.dropped_here(TransferActions::MOVE);
        signal(&lifts, 1, Signal::Retire);
        assert_eq!(*log.borrow(), [SourceEvent::Began], "{conclusion:?}");
        let read = target.serve(RepresentationIndex(0), TransferLimits::default());
        assert!(!matches!(read, Err(TransferError::SourceGone)), "{read:?}");
        if let Some(conclusion) = conclusion {
            target.concluded(conclusion);
        }
        drop(target);
        assert_eq!(*log.borrow(), [SourceEvent::Began, SourceEvent::Ended(end)]);
    }
}
