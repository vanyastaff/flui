//! The loop's wait for a window opened through `Windows` (ADR-0446): an
//! admitted open counts as a window the loop waits for from its admission,
//! so `ExitPolicy::OnLastWindowClosed` does not end the loop while the open
//! waits for the owner turn that starts it, and the count goes once the open
//! is cancelled or its window installed.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::Ordering;

use flui_view::{NewWindow, OpenWindow, Windows};
use flui_widgets::SizedBox;

use crate::app::Application;
use crate::app::runner::host::APP_RUNTIME;
use crate::testing::HeadlessRun;

/// How many windows the loop waits for that are not installed yet.
fn waited_for() -> usize {
    APP_RUNTIME.with(|slot| {
        slot.borrow()
            .pending_window_reservations
            .load(Ordering::Acquire)
    })
}

/// An open is counted from its admission, before any owner turn starts it;
/// a cancel and an installation each end the count.
///
/// Fails if the reservation is taken only when the owner turn starts the
/// native open: an exit-policy question asked between the admission and
/// that turn finds no window and ends the loop.
#[test]
fn an_admitted_open_counts_until_it_is_cancelled_or_installed() {
    let capability: Rc<RefCell<Option<Windows>>> = Rc::default();
    let ready = Rc::clone(&capability);
    let application = Application::new().on_ready(move |_, windows| {
        ready.replace(windows);
    });
    let run = HeadlessRun::start(application, SizedBox::new(10.0, 10.0));
    run.run_owner_turn();
    let windows = capability
        .borrow()
        .clone()
        .expect("the desktop runner hands on_ready the capability");
    let before = waited_for();

    let cancelled = windows
        .open(NewWindow::new(), SizedBox::new(10.0, 10.0))
        .expect("the runner admits the open");
    assert_eq!(waited_for(), before + 1, "the admitted open is waited for");
    drop(cancelled);
    assert_eq!(waited_for(), before, "the cancelled open is not");

    let opened = windows
        .open(NewWindow::new(), SizedBox::new(10.0, 10.0))
        .expect("the runner admits the open");
    assert_eq!(waited_for(), before + 1, "the admitted open is waited for");
    for _ in 0..8 {
        run.run_owner_turn();
    }
    assert!(opened.state().is_open(), "the window opens");
    assert_eq!(
        waited_for(),
        before,
        "the installed window is not waited for"
    );
    drop::<OpenWindow>(opened);
    drop(run);
}
