//! `Reached`: a value is read only where its making was marked (ADR-0594).

use std::panic::{AssertUnwindSafe, catch_unwind};

use flui_foundation::reached::Reached;

/// Red-check: `expect_marked` lets every reader through.
///
/// ```diff
/// src/reached.rs
/// -        if !self.0.load(Ordering::Relaxed) {
/// +        if false && !self.0.load(Ordering::Relaxed) {
/// ```
#[test]
fn a_value_read_before_its_making_is_marked_is_refused_aloud() {
    static MADE: Reached = Reached::new();

    let read = catch_unwind(|| MADE.expect_marked());
    assert!(read.is_err(), "nothing was marked, so nothing may be read");

    MADE.mark();
    MADE.expect_marked();
    MADE.mark();
    MADE.expect_marked();
}

/// The mark is relaxed, and what hands the value over carries it.
#[test]
fn a_thread_that_is_handed_a_value_finds_its_making_marked() {
    for _ in 0..200 {
        let made = Reached::new();
        let (send, receive) = std::sync::mpsc::sync_channel::<u32>(1);
        std::thread::scope(|scope| {
            let made = &made;
            let reader = scope.spawn(move || {
                let value = receive.recv().expect("the value is sent");
                catch_unwind(AssertUnwindSafe(|| made.expect_marked())).map(|()| value)
            });
            made.mark();
            send.send(7).expect("the reader waits");
            assert_eq!(reader.join().expect("the reader ends").ok(), Some(7));
        });
    }
}
