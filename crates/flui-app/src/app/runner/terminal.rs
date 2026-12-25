//! The loop's terminal failure (ADR-0258 §2, §3): a panic nothing is left to
//! continue after waits in the host's slot while the loop quits and the exit
//! order writes what the application persisted, and is then resumed, so the
//! process exits 101 with the panic's text printed once, where it happened.

use flui_foundation::panic::{CaughtPanic, catch};
use std::any::Any;

use super::host::APP_RUNTIME;

/// Hold `failure` as the loop's terminal failure, unless one is held
/// already: the first stays, a later one is logged and discarded. The slot
/// keeps text: an inert payload (`&'static str`, `String`) as it is, an
/// opaque one's description, the payload itself discarded under containment
/// (ADR-0281 §2).
pub(super) fn hold_terminal(failure: CaughtPanic, during: &'static str) {
    let held = if failure.text().is_some() {
        failure.into_payload()
    } else {
        drop(failure);
        Box::new(String::from("a panic whose payload is not text"))
    };
    let refused = APP_RUNTIME.with(|slot| match slot.try_borrow_mut() {
        Ok(mut state) if state.terminal.is_none() => {
            state.terminal = Some(held);
            None
        }
        Ok(_) | Err(_) => Some(held),
    });
    if let Some(later) = refused {
        contain_diagnostic(|| {
            tracing::error!(
                during,
                panic = flui_foundation::panic::payload_text(later.as_ref()),
                "a later terminal failure; the first one is the one resumed"
            );
        });
        flui_foundation::panic::discard_payload(later);
    }
}

/// Whether the loop holds a terminal failure: the application's panic is
/// ending the run.
pub(super) fn is_terminal() -> bool {
    APP_RUNTIME
        .try_with(|slot| {
            slot.try_borrow()
                .is_ok_and(|state| state.terminal.is_some())
        })
        .unwrap_or(false)
}

/// The text of the terminal failure the loop holds, which stays held.
#[cfg(all(
    feature = "testing",
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
pub(crate) fn held_panic_text() -> Option<String> {
    APP_RUNTIME
        .try_with(|slot| {
            let state = slot.try_borrow().ok()?;
            let held = state.terminal.as_deref()?;
            flui_foundation::panic::payload_text(held).map(str::to_owned)
        })
        .ok()
        .flatten()
}

/// A started loop's hold on its terminal failure, dropped once the loop is torn down: a failure
/// nobody took by then, of a loop dropped before its end was reported, goes with it and is none of
/// the next loop's on the thread.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
pub(super) struct TerminalOwner;

#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
impl TerminalOwner {
    /// Take the failure to resume it, the loop's exit order having run.
    pub(super) fn take(self) -> Option<Box<dyn Any + Send>> {
        take_terminal()
    }
}

#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
impl Drop for TerminalOwner {
    fn drop(&mut self) {
        // The slot keeps text, so nothing of the application runs here.
        drop(take_terminal());
    }
}

/// Take the loop's terminal failure, to resume once the exit order ran or,
/// in a test, once `RunRaising::run_raising` returns.
#[cfg_attr(
    all(target_arch = "wasm32", not(test)),
    expect(
        dead_code,
        reason = "the web loop never returns, so no exit order runs after it"
    )
)]
pub(super) fn take_terminal() -> Option<Box<dyn Any + Send>> {
    APP_RUNTIME
        .try_with(|slot| slot.try_borrow_mut().ok()?.terminal.take())
        .ok()
        .flatten()
}

/// `Platform::run` for a test, which raises the panic the run held as its
/// terminal failure once it returns. The runner's own exit resumes that
/// panic; a test that calls `run` itself skips that exit, so without this an
/// assertion inside the application handler fails no test.
#[cfg(test)]
pub(crate) trait RunRaising {
    /// Runs `handler`, then resumes the panic the run held, if any.
    fn run_raising(
        self,
        handler: std::rc::Rc<dyn flui_native::AppHandler>,
    ) -> Result<(), flui_native::PlatformError>;
}

#[cfg(test)]
impl<P: flui_native::Platform + ?Sized> RunRaising for Box<P> {
    fn run_raising(
        self,
        handler: std::rc::Rc<dyn flui_native::AppHandler>,
    ) -> Result<(), flui_native::PlatformError> {
        assert!(
            !is_terminal(),
            "a terminal failure an earlier run on this thread held was never taken"
        );
        let ended = self.run(handler);
        if let Some(payload) = take_terminal() {
            std::panic::resume_unwind(payload);
        }
        ended
    }
}

/// Run `body`, a step of the loop's exit that drops application values: a
/// panic in it is the loop's terminal failure (ADR-0258 §2), held for the
/// exit's end while the rest of the exit runs.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
pub(super) fn contain_terminal(during: &'static str, body: impl FnOnce()) {
    if let Err(payload) = catch(body) {
        hold_terminal(payload, during);
    }
}

/// Run `body`, a platform handler's whole method (ADR-0258 §4): a panic that
/// leaves it is held as the loop's terminal failure, the loop is asked to
/// quit, and the method answers `failed` instead of unwinding into the
/// platform.
pub(super) fn contained<R>(failed: R, during: &'static str, body: impl FnOnce() -> R) -> R {
    match catch(body) {
        Ok(answer) => answer,
        Err(payload) => {
            hold_terminal(payload, during);
            request_terminal_quit();
            failed
        }
    }
}

/// Ask the loop to end after a terminal failure, as a program quit does.
fn request_terminal_quit() {
    drop(catch(|| {
        let _ = super::host::with_owner_platform(flui_native::OwnerPlatform::quit);
    }));
}

/// Run `report`, a log of a failure already contained: a subscriber that
/// panics while it reports cannot replace the failure, so its payload is
/// discarded under containment.
pub(super) fn contain_diagnostic(report: impl FnOnce()) {
    drop(catch(report));
}
