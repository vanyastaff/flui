//! `testing::eventually` asks until there is an answer, and says what never came.

use std::cell::Cell;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use flui_foundation::panic::catch;
use flui_foundation::testing::{child, eventually, try_eventually};

/// Longer than any machine takes.
const LONG: Duration = Duration::from_secs(30);

#[test]
fn an_answer_ends_the_wait_and_is_asked_for_no_more() {
    let asks = Cell::new(0);
    let third = eventually("the third ask", LONG, || {
        asks.set(asks.get() + 1);
        (asks.get() == 3).then(|| asks.get())
    });
    assert_eq!((third, asks.get()), (3, 3));
}

#[test]
fn what_another_thread_sends_is_returned() {
    let (send, sent) = mpsc::channel();
    let (go, gone) = mpsc::channel();
    let thread = thread::spawn(move || {
        gone.recv().expect("the wait began");
        send.send(String::from("sent")).expect("the test waits");
    });
    let mut go = Some(go);
    let word = eventually("the other thread sends", LONG, || {
        if let Some(go) = go.take() {
            go.send(()).expect("the thread waits");
        }
        sent.try_recv().ok()
    });
    assert_eq!(word, "sent");
    thread.join().expect("the thread ends");
}

/// Red-check: the limit is looked at after the ask, so an ask that outlasts it is the last.
/// ```diff
/// src/testing/eventually.rs
/// -        if waited >= limit {
/// +        if start.elapsed() >= limit {
/// ```
#[test]
fn the_condition_is_asked_once_more_after_the_limit() {
    let limit = Duration::from_millis(5);
    let mut asks = 0;
    let second = try_eventually(limit, || {
        asks += 1;
        if asks == 1 {
            // The first ask itself takes the whole limit, as on a machine that gives this
            // thread no turn.
            let start = Instant::now();
            while start.elapsed() <= limit {
                thread::yield_now();
            }
        }
        (asks == 2).then_some(asks)
    });
    assert_eq!(second, Ok(2));
    assert!(try_eventually(Duration::ZERO, || Some(())).is_ok());
}

#[test]
fn a_wait_in_vain_says_what_did_not_come() {
    let mut asks = 0;
    let caught = catch(|| {
        eventually("the moon falls", Duration::from_millis(20), || {
            asks += 1;
            None::<()>
        });
    })
    .expect_err("it does not");
    let text = caught.text().expect("it has a text");
    assert!(text.starts_with("the moon falls: not in "), "{text}");
    assert!(text.ends_with(&format!("asked {asks} times")), "{text}");
    assert!((2..20).contains(&asks), "the pauses grow: {asks} asks");
}

/// Red-check: the panic names the helper's own line.
/// ```diff
/// src/testing/eventually.rs
/// -#[track_caller]
/// +
/// ```
#[cfg(not(miri))] // Miri starts no processes.
#[test]
fn a_wait_in_vain_names_the_line_that_waits() {
    let line = line!() + 3;
    let caught = catch(|| {
        child::of_this_test().run(|| {
            eventually("the moon falls", Duration::ZERO, || None::<()>);
        });
    });
    let text = caught.expect_err("it does not");
    let text = text.text().expect("it has a text");
    assert!(text.contains(&format!("eventually.rs:{line}:")), "{text}");
}
