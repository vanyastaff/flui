//! Who keeps a window's screen on ([`WindowHandle::keep_screen_on`]).

use std::cell::Cell;
use std::rc::{Rc, Weak};

use flui_platform::{SubmitError, WindowCommand};

use super::{Shared, WindowHandle};

/// Keeps the screen of the window it was taken from lit while it lives and the
/// window is seen ([`WindowHandle::keep_screen_on`]). Does not retain the
/// window.
#[must_use = "dropping the hold lets the screen turn off"]
pub struct ScreenHold {
    shared: Weak<Shared>,
}

impl std::fmt::Debug for ScreenHold {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScreenHold").finish_non_exhaustive()
    }
}

impl Drop for ScreenHold {
    fn drop(&mut self) {
        let Some(shared) = self.shared.upgrade() else {
            return;
        };
        shared.screen.holds.update(|holds| holds - 1);
        shared.follow_screen();
    }
}

/// The holds on a window's screen, and what the window was last asked for them.
#[derive(Default)]
pub(super) struct ScreenHolds {
    holds: Cell<usize>,
    /// Whether the window's content can be seen
    /// ([`WindowState::is_seen`](flui_platform::WindowState::is_seen)), as the
    /// last state published says; `None` until one is published or the first
    /// hold reads the control's.
    seen: Cell<Option<bool>>,
    /// The [`WindowCommand::KeepScreenOn`] the window took last.
    asked: Cell<bool>,
}

impl ScreenHolds {
    /// A state was published: the next [`Shared::follow_screen`] acts on it.
    pub(super) fn published(&self, seen: bool) {
        self.seen.set(Some(seen));
    }
}

impl Shared {
    /// Ask the window to keep its screen on, or no more, if what it was asked
    /// last is not what its holds want now. A window that is not seen is asked
    /// for nothing: its screen shows something else.
    ///
    /// # Errors
    /// What the control refuses with. The window is asked again as its next
    /// state is delivered or its next hold is taken. What the system refuses
    /// the window later is told in the log alone.
    fn ask_for_the_screen(&self) -> Result<(), SubmitError> {
        let wanted = self.screen.holds.get() > 0 && self.screen.seen.get() == Some(true);
        if self.closed.get() || self.screen.asked.replace(wanted) == wanted {
            return Ok(());
        }
        self.control
            .submit(WindowCommand::KeepScreenOn(wanted))
            .inspect_err(|_| self.screen.asked.set(!wanted))
    }

    /// [`Self::ask_for_the_screen`] where nobody takes the refusal.
    pub(super) fn follow_screen(&self) {
        if let Err(error) = self.ask_for_the_screen() {
            tracing::debug!(%error, "the window was not asked about its screen");
        }
    }
}

impl WindowHandle {
    /// Keep the display lit while the returned hold lives and the window is
    /// seen, though nobody touches the machine: a video, a recipe, a route.
    ///
    /// Holds add up: the screen may turn off once the last one is dropped. A
    /// window that its state reports hidden, minimized or covered
    /// ([`WindowState::is_seen`](flui_platform::WindowState::is_seen)) lets the
    /// screen go and takes it back as it is seen again, on every platform. The
    /// widget `KeepScreenOn` of `flui-widgets` holds it for as long as its
    /// child is shown.
    ///
    /// The window asks its system after this returns: that the system then
    /// refuses, as a browser does whose battery runs low, is told in the log
    /// alone.
    ///
    /// # Errors
    /// [`SubmitError::Admission`] with
    /// [`Unsupported`](flui_platform::AdmissionError::Unsupported) where the
    /// window system does not keep it
    /// ([`WindowCapabilities::keeps_screen_on`](flui_platform::WindowCapabilities::keeps_screen_on)),
    /// [`SubmitError::Closed`] once the window has closed.
    pub fn keep_screen_on(&self) -> Result<ScreenHold, SubmitError> {
        let shared = self.open()?;
        let state = shared.control.state();
        let _supported = WindowCommand::KeepScreenOn(true).admit(&state.capabilities)?;
        if shared.screen.seen.get().is_none() {
            shared.screen.seen.set(Some(state.is_seen()));
        }
        shared.screen.holds.update(|holds| holds + 1);
        let hold = ScreenHold {
            shared: Rc::downgrade(&shared),
        };
        shared.ask_for_the_screen()?;
        Ok(hold)
    }
}
