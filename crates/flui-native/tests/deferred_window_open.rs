//! The headless host's deferred window opens: a request nobody resolved,
//! and a resolve with nothing asked for.

use std::cell::RefCell;
use std::rc::Rc;

use flui_native::testing::{HeadlessDeferredWindowOpens, HeadlessPlatform};
use flui_native::{OwnerPlatform, Platform as _, WindowOpen};
use flui_platform::{WindowHandler, WindowOptions};
use flui_testing::window_handler::RecordingWindowHandler;

/// A headless owner whose window opens resolve only when the test says so.
fn deferred_owner() -> (OwnerPlatform, HeadlessDeferredWindowOpens) {
    let platform = HeadlessPlatform::new();
    let deferred = platform.enable_deferred_window_open();
    let saved = Rc::new(RefCell::new(None));
    let installed = Rc::clone(&saved);
    Box::new(platform)
        .run(crate::app::on_ready(move |owner| {
            *installed.borrow_mut() = Some(owner);
            Ok(())
        }))
        .expect("headless owner");
    let owner = saved.borrow_mut().take().expect("started owner");
    (owner, deferred)
}

/// Panics when dropped: the drop of application code a host must contain.
struct PanicsOnDrop;

impl Drop for PanicsOnDrop {
    fn drop(&mut self) {
        panic!("a handler's capture panicked in its drop");
    }
}

/// A request nobody resolved drops its handler with the platform, under the
/// owner's containment: a capture that panics in its drop does not unwind
/// out of the platform's drop, and the handler is still let go of.
#[test]
fn an_unresolved_open_drops_its_handler_under_containment() {
    let ledger = flui_testing::drop_ledger::DropLedger::new();
    let (owner, deferred) = deferred_owner();
    let handler = RecordingWindowHandler::new();
    let sentinel = ledger.plant();
    let panics = PanicsOnDrop;
    handler.react_to_close(move || {
        let _held = (&sentinel, &panics);
    });
    let open = owner
        .open_window(WindowOptions::default(), handler as Rc<dyn WindowHandler>)
        .expect("the owner takes the open");
    assert!(
        matches!(open, WindowOpen::Pending(_)),
        "a deferred owner answers pending"
    );

    drop(open);
    drop(deferred);
    drop(owner);

    assert_eq!(ledger.live(), 0, "the unresolved handler was let go of");
}

/// With nothing asked for, there is nothing to resolve.
#[test]
fn resolving_with_no_open_asked_for_resolves_nothing() {
    let (_owner, deferred) = deferred_owner();
    assert!(deferred.resolve_next().is_none());
}
