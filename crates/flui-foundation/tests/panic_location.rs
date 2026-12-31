//! Where a contained panic was raised (ADR-0537).
//!
//! Each case installs the recording hook; nextest runs each in a process of
//! its own, so the one that installs after an unwind finds none installed.
//! Every `None` asserted here stands beside a located control in the same
//! case, so a recording that never ran cannot pass it.

use flui_foundation::panic::{
    CaughtPanic, FirstPanic, PanicLocation, PanicRecovery, catch, location,
};

fn caught_at(run: impl FnOnce()) -> CaughtPanic {
    catch(run).expect_err("the run panics")
}

#[track_caller]
fn assert_at(location: Option<&PanicLocation>, line: u32) {
    let location = location.expect("the catch tells where the panic was raised");
    assert_eq!(location.line(), line, "{location}");
    assert!(location.file().ends_with("panic_location.rs"), "{location}");
}

#[test]
fn a_caught_panic_names_the_line_that_raised_it() {
    location::install_hook();

    let line = line!() + 1;
    let caught = caught_at(|| panic!("by catch"));
    assert_at(caught.location(), line);

    let mut first = FirstPanic::new();
    let line = line!() + 1;
    first.contain(|| panic!("by contain {}", 1));
    assert_at(first.held_location(), line);

    let mut recovery = PanicRecovery::new();
    let line = line!() + 1;
    recovery.run(|| panic!("by recovery"));
    let failure = recovery.into_failure().expect("the run panicked");
    assert_at(failure.location(), line);
}

#[test]
fn two_panics_with_one_text_keep_the_first_line_through_a_recovery() {
    location::install_hook();
    let first_line = std::cell::Cell::new(0);
    let caught = caught_at(|| {
        let mut recovery = PanicRecovery::new();
        // Std's own message, the same for every `None`.
        first_line.set(line!() + 1);
        recovery.run(|| none().unwrap());
        recovery.run(|| none().unwrap());
        recovery.finish();
    });
    assert_at(caught.location(), first_line.get());
}

/// A catch inside the run ends the records of what it caught, so a raise of the same text after
/// it is the enclosing catch's alone; a payload the inner catch hands on as a bare box leaves a
/// record that names no line, so the enclosing catch of a bare resume names none.
#[test]
fn an_inner_catch_ends_its_records_and_a_bare_hand_off_names_no_line() {
    location::install_hook();

    let line = std::cell::Cell::new(0);
    let caught = caught_at(|| {
        drop(catch(|| none().unwrap()));
        line.set(line!() + 1);
        none().unwrap();
    });
    assert_at(caught.location(), line.get());

    let caught = caught_at(|| {
        let mut first = FirstPanic::new();
        first.contain(|| panic!("handed on"));
        // A same-text raise caught raw stays in the run's records.
        caught_raw(|| panic!("handed on"));
        let payload = first.into_payload().expect("the run panicked");
        std::panic::resume_unwind(payload);
    });
    assert_eq!(
        caught.location(),
        None,
        "a bare resume names no line, not the raw raise's"
    );
}

/// Raises and catches around the crate's own catch, so that nothing claims the record.
fn caught_raw(run: impl FnOnce() + std::panic::UnwindSafe) {
    #[expect(
        clippy::disallowed_methods,
        reason = "ADR-0287: the test needs a catch that `flui_foundation::panic` does not see"
    )]
    let raised = std::panic::catch_unwind(run);
    drop(raised);
}

/// A `None` the compiler cannot see through, so `unwrap` panics with std's own text.
fn none() -> Option<()> {
    std::hint::black_box(None)
}

#[test]
fn a_resumed_panic_keeps_its_line_in_the_next_catch_and_on_another_thread() {
    location::install_hook();

    let line = line!() + 1;
    let inner = caught_at(|| panic!("resumed"));
    let outer = caught_at(|| inner.raise());
    assert_at(outer.location(), line);

    let mut held = FirstPanic::new();
    let line = line!() + 1;
    held.contain(|| panic!("held then resumed"));
    let outer = caught_at(|| held.resume());
    assert_at(outer.location(), line);

    let line = line!() + 1;
    let from_worker = std::thread::spawn(|| caught_at(|| panic!("on a worker")))
        .join()
        .expect("the worker contained its panic");
    let on_owner = caught_at(|| from_worker.raise());
    assert_at(on_owner.location(), line);
}

#[test]
fn a_same_text_raise_caught_raw_inside_the_run_leaves_no_location() {
    location::install_hook();

    // Control: a raw catch of another text inside the run does not matter.
    let line = line!() + 3;
    let caught = caught_at(|| {
        caught_raw(|| panic!("another text"));
        panic!("same text");
    });
    assert_at(caught.location(), line);

    let caught = caught_at(|| {
        caught_raw(|| panic!("same text"));
        panic!("same text");
    });
    assert_eq!(caught.location(), None);
}

/// Raises and catches `count` panics of their own text while it drops.
struct RaisesOnDrop(usize);

impl Drop for RaisesOnDrop {
    fn drop(&mut self) {
        for raise in 0..self.0 {
            caught_raw(|| panic!("raised on drop {raise}"));
        }
    }
}

/// Raises and catches `.0` panics of other texts while it drops, then one of the text `.1`.
struct RaisesOnDropThenOnce(usize, &'static str);

impl Drop for RaisesOnDropThenOnce {
    fn drop(&mut self) {
        drop(RaisesOnDrop(self.0));
        let text = self.1;
        caught_raw(|| std::panic::panic_any(text));
    }
}

#[test]
fn a_raise_whose_record_sixteen_newer_ones_evicted_has_no_location() {
    location::install_hook();

    let line = line!() + 3;
    let caught = caught_at(|| {
        let _raises = RaisesOnDrop(15);
        panic!("kept");
    });
    assert_at(caught.location(), line);

    let caught = caught_at(|| {
        let _raises = RaisesOnDrop(16);
        panic!("evicted");
    });
    assert_eq!(caught.location(), None);

    let caught = caught_at(|| {
        let _raises = RaisesOnDropThenOnce(16, "evicted beside its own text");
        std::panic::panic_any("evicted beside its own text");
    });
    assert_eq!(
        caught.location(),
        None,
        "a same-text record raised after it does not stand in for the evicted one"
    );
}

/// Installs the hook while it drops.
struct InstallsOnDrop;

impl Drop for InstallsOnDrop {
    fn drop(&mut self) {
        location::install_hook();
    }
}

#[test]
fn the_hook_installs_after_an_unwind_and_calls_the_hook_it_found() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let calls = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&calls);
    std::panic::set_hook(Box::new(move |_| {
        seen.fetch_add(1, Ordering::Relaxed);
    }));

    // Called while the thread unwinds, the install waits for the next call.
    let unrecorded = caught_at(|| {
        let _install = InstallsOnDrop;
        panic!("before the install");
    });
    assert_eq!(unrecorded.location(), None);
    assert_eq!(calls.load(Ordering::Relaxed), 1);

    location::install_hook();
    let line = line!() + 1;
    let caught = caught_at(|| panic!("after the install"));
    assert_at(caught.location(), line);
    assert_eq!(
        calls.load(Ordering::Relaxed),
        2,
        "the hook it found still runs"
    );
}
