//! Who has a window fullscreen, and what becomes of its mode when they are done
//! ([`WindowHandle::enter_fullscreen`]).

use std::cell::Cell;
use std::rc::{Rc, Weak};

use flui_platform::{SubmitError, WindowCommand, WindowMode};

use super::{Shared, WindowHandle};

/// Has the window it was taken from fullscreen while it lives
/// ([`WindowHandle::enter_fullscreen`]). Does not retain the window.
#[must_use = "dropping the hold leaves fullscreen"]
pub struct FullscreenHold {
    shared: Weak<Shared>,
    id: u64,
}

impl std::fmt::Debug for FullscreenHold {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FullscreenHold").finish_non_exhaustive()
    }
}

impl FullscreenHold {
    /// Whether the window was fullscreen for this hold and is no more: the user
    /// left it, or [`WindowHandle::set_mode`] did. On its way in it has not left,
    /// nor has a minimized window. A window that a newer hold makes fullscreen
    /// again has still left this one.
    #[must_use]
    pub fn has_left(&self) -> bool {
        self.shared
            .upgrade()
            .is_some_and(|shared| self.id < shared.fullscreen.left_before.get())
    }
}

impl Drop for FullscreenHold {
    fn drop(&mut self) {
        let Some(shared) = self.shared.upgrade() else {
            return;
        };
        shared.fullscreen.holds.update(|holds| holds - 1);
        shared.give_the_mode_back();
    }
}

/// Where the window is on its way into fullscreen and out of it again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Way {
    /// No hold asks for its mode.
    #[default]
    Free,
    /// It was asked in, and no state published says it is there. `back` is the
    /// mode it is given afterwards: none where the mode is not the holds' own,
    /// since the window was fullscreen before them or somebody else set it.
    Entering { back: Option<WindowMode> },
    /// It is there.
    Entered { back: Option<WindowMode> },
    /// It was there, and left while a hold stands.
    Left { back: Option<WindowMode> },
    /// The application set another mode while a hold stands. A fullscreen state
    /// after it is an older answer, so only the application or a new hold ends
    /// this.
    SetAway,
    /// The last hold is gone and the window minimized: it is asked out as it
    /// comes back. Unless it `has_arrived`, which a state published says, a new
    /// hold asks it in again.
    Owes { back: WindowMode, has_arrived: bool },
    /// It came back: the next [`Shared::follow_fullscreen`] asks it out.
    Due { back: WindowMode },
    /// It was asked out, and no state published says it is.
    Leaving { back: WindowMode },
}

/// The holds that have a window fullscreen.
#[derive(Default)]
pub(super) struct FullscreenHolds {
    holds: Cell<usize>,
    taken: Cell<u64>,
    /// The window left fullscreen for the holds taken before this one.
    left_before: Cell<u64>,
    way: Cell<Way>,
}

impl FullscreenHolds {
    /// A state with this mode was published: the next
    /// [`Shared::follow_fullscreen`] acts on it.
    pub(super) fn published(&self, mode: WindowMode) {
        if mode == WindowMode::Minimized {
            return;
        }
        let there = mode == WindowMode::Fullscreen;
        self.way.set(match self.way.get() {
            Way::Entering { back } if there => Way::Entered { back },
            Way::Left { back } if there => {
                self.left_before.set(0);
                Way::Entered { back }
            }
            Way::Entered { back } if !there => {
                self.on_fullscreen_left();
                Way::Left { back }
            }
            Way::Owes { back, .. } if there => Way::Due { back },
            Way::Owes { .. } | Way::Due { .. } | Way::Leaving { .. } if !there => Way::Free,
            way => way,
        });
    }

    /// The application set the window's mode itself: it is not set back. In
    /// another one than fullscreen the window has left the holds that stand,
    /// also where it was never seen to arrive, and the next hold enters anew.
    pub(super) fn mode_was_set(&self, mode: WindowMode) {
        self.way.set(match self.way.get() {
            Way::Entering { .. } | Way::Entered { .. } | Way::Left { .. } | Way::SetAway
                if mode != WindowMode::Fullscreen =>
            {
                self.on_fullscreen_left();
                Way::SetAway
            }
            Way::Entering { .. } => Way::Entering { back: None },
            Way::Entered { .. } => Way::Entered { back: None },
            Way::Left { .. } | Way::SetAway => Way::Left { back: None },
            Way::Owes { .. } | Way::Due { .. } | Way::Leaving { .. } | Way::Free => Way::Free,
        });
    }

    /// The window left fullscreen for every hold taken so far.
    fn on_fullscreen_left(&self) {
        self.left_before.set(self.taken.get());
    }
}

impl Shared {
    /// The last hold may be gone: ask for the mode the window had, or see to it
    /// that it is asked later.
    fn give_the_mode_back(&self) {
        if self.fullscreen.holds.get() > 0 || self.closed.get() {
            return;
        }
        let way = self.fullscreen.way.replace(Way::Free);
        let mode = self.control.state().mode;
        let back = match way {
            Way::Entering { back: Some(back) } | Way::Entered { back: Some(back) }
                if mode == WindowMode::Minimized =>
            {
                self.fullscreen.way.set(Way::Owes {
                    back,
                    has_arrived: matches!(way, Way::Entered { .. }),
                });
                return;
            }
            Way::Entering { back } | Way::Entered { back } => back,
            // Withdraws what the system may still hold of the request, as a
            // window in split screen does, and takes no other mode away.
            Way::Left { back } => back.and((mode == WindowMode::Normal).then_some(mode)),
            Way::Free | Way::SetAway | Way::Owes { .. } | Way::Due { .. } | Way::Leaving { .. } => {
                None
            }
        };
        if let Some(back) = back {
            self.leave_for(back);
        }
    }

    fn leave_for(&self, back: WindowMode) {
        self.fullscreen.way.set(Way::Leaving { back });
        if let Err(error) = self.control.submit(WindowCommand::SetMode(back)) {
            self.fullscreen.way.set(Way::Free);
            tracing::debug!(%error, "the window was not asked out of fullscreen");
        }
    }

    /// A window that was minimized as its last hold went is asked out of
    /// fullscreen once it is back in it.
    pub(super) fn follow_fullscreen(&self) {
        if let Way::Due { back } = self.fullscreen.way.get()
            && !self.closed.get()
        {
            self.leave_for(back);
        }
    }
}

impl WindowHandle {
    /// Have the window fullscreen while the returned hold lives: a film, a
    /// presentation, a game. On a phone the system bars are hidden, on a desktop
    /// the window fills its display.
    ///
    /// Holds add up, and the last one dropped gives the window the mode it had
    /// before the first, whatever way the page that held it went. A window that
    /// was fullscreen without a hold stays so. Where the user leaves fullscreen
    /// the hold says so ([`FullscreenHold::has_left`]) and changes nothing more;
    /// a new one enters again. After [`Self::set_mode`] the mode is the caller's
    /// and is not set back. The widget `Fullscreen` of `flui-widgets` keeps a
    /// hold for as long as its child is shown.
    ///
    /// The window asks its system after this returns, and a browser refuses
    /// where the user did not just press something.
    ///
    /// # Errors
    /// [`SubmitError::Admission`] with
    /// [`Unsupported`](flui_platform::AdmissionError::Unsupported) where the
    /// window cannot fill its display
    /// ([`WindowCapabilities::enters_fullscreen`](flui_platform::WindowCapabilities::enters_fullscreen)),
    /// [`SubmitError::Closed`] once the window has closed.
    pub fn enter_fullscreen(&self) -> Result<FullscreenHold, SubmitError> {
        const FULLSCREEN: WindowCommand = WindowCommand::SetMode(WindowMode::Fullscreen);

        let shared = self.open()?;
        let state = shared.control.state();
        let _supported = FULLSCREEN.admit(&state.capabilities)?;
        let way = shared.fullscreen.way.get();
        let there = state.mode == WindowMode::Fullscreen;
        let entering = match way {
            Way::Entered { .. } => way,
            // Not asked out yet: it stays.
            Way::Owes {
                back,
                has_arrived: true,
            }
            | Way::Due { back } => Way::Entered { back: Some(back) },
            // It was fullscreen without a hold, and stays so after this one.
            Way::Free if there => Way::Entered { back: None },
            Way::Entering { back } => Way::Entering { back },
            Way::Owes { back, .. } | Way::Leaving { back } => Way::Entering { back: Some(back) },
            Way::Free | Way::Left { .. } | Way::SetAway => Way::Entering {
                back: Some(match state.mode {
                    WindowMode::Maximized => WindowMode::Maximized,
                    _ => WindowMode::Normal,
                }),
            },
        };
        // A request that was refused later is told by nothing, so a window on its
        // way in is asked again.
        // The record first: a window system may answer inside the request.
        shared.fullscreen.way.set(entering);
        if matches!(entering, Way::Entering { .. }) {
            shared
                .control
                .submit(FULLSCREEN)
                .inspect_err(|_| shared.fullscreen.way.set(way))?;
        }
        shared.fullscreen.holds.update(|holds| holds + 1);
        let id = shared.fullscreen.taken.get();
        shared.fullscreen.taken.set(id + 1);
        Ok(FullscreenHold {
            shared: Rc::downgrade(&shared),
            id,
        })
    }
}
