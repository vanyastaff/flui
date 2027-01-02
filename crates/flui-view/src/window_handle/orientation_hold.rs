//! Who holds a window's screen in one orientation
//! ([`WindowHandle::hold_orientation`]).

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use flui_platform::{ScreenOrientation, SubmitError, WindowCommand};

use super::{Shared, WindowHandle};

/// Holds the screen of the window it was taken from in one orientation while
/// it lives and no newer one does ([`WindowHandle::hold_orientation`]). Does
/// not retain the window.
#[must_use = "dropping the hold lets the screen turn"]
pub struct OrientationHold {
    shared: Weak<Shared>,
    id: u64,
}

impl std::fmt::Debug for OrientationHold {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OrientationHold").finish_non_exhaustive()
    }
}

impl OrientationHold {
    /// Ask for `orientation` from now on, in the place this hold has among the
    /// others. The orientation it asks for already changes nothing.
    ///
    /// # Errors
    /// As [`WindowHandle::hold_orientation`]; the hold then asks for what it did.
    pub fn set(&self, orientation: ScreenOrientation) -> Result<(), SubmitError> {
        let shared = self.shared.upgrade().ok_or(SubmitError::Closed)?;
        shared.admits_orientation(orientation)?;
        let Some(before) = shared.orientation.wanted_by(self.id) else {
            return Ok(());
        };
        if before.orientation == orientation {
            return shared.ask_for_the_orientation();
        }
        let stood = before.way_up().unwrap_or(before.stood);
        let was_turned_over = before.is_covered && before.is_turned_over;
        let is_turned_over =
            was_turned_over || shared.is_turned() && !shared.orientation.decides(self.id);
        let orientation_request = OrientationRequest {
            orientation,
            stood: if is_turned_over {
                stood
            } else {
                shared.stands()
            },
            is_turned_over,
            is_covered: before.is_covered,
        };
        shared.orientation.set(self.id, orientation_request);
        shared
            .ask_for_the_orientation()
            .inspect_err(|_| shared.orientation.set(self.id, before))
    }

    /// The page that took the hold is out of sight: until [`Self::uncover`] it
    /// asks for nothing, and keeps the way up its page had.
    pub fn cover(&self) {
        let Some(shared) = self.shared.upgrade() else {
            return;
        };
        if shared.orientation.cover(self.id)
            && let Err(error) = shared.ask_for_the_orientation()
        {
            tracing::debug!(%error, "the window was not asked about its orientation");
        }
    }

    /// The page is in sight again: the hold asks for what it did, as the newest
    /// one. [`ScreenOrientation::Current`] is the way up its page had, where
    /// another hold turned the screen meanwhile, and the way the screen stands
    /// now where none did.
    ///
    /// # Errors
    /// As [`WindowHandle::hold_orientation`]; the hold then stays covered.
    pub fn uncover(&self) -> Result<(), SubmitError> {
        let shared = self.shared.upgrade().ok_or(SubmitError::Closed)?;
        if shared.closed.get() {
            return Err(SubmitError::Closed);
        }
        let Some(before) = shared.orientation.wanted_by(self.id) else {
            return Ok(());
        };
        shared.orientation.uncover(self.id, shared.stands());
        shared
            .ask_for_the_orientation()
            .inspect_err(|_| shared.orientation.set(self.id, before))
    }
}

impl Drop for OrientationHold {
    fn drop(&mut self) {
        let Some(shared) = self.shared.upgrade() else {
            return;
        };
        shared
            .orientation
            .holds
            .borrow_mut()
            .retain(|&(id, _)| id != self.id);
        if let Err(error) = shared.ask_for_the_orientation() {
            tracing::debug!(%error, "the window was not asked about its orientation");
        }
    }
}

/// What a hold asks for.
#[derive(Clone, Copy, Debug)]
struct OrientationRequest {
    /// In the words of its page.
    orientation: ScreenOrientation,
    /// Which way up the screen was as the page asked.
    stood: ScreenOrientation,
    /// The screen was turned for another hold since. [`ScreenOrientation::Current`]
    /// would keep it as that one left it, so `stood` is asked for instead.
    is_turned_over: bool,
    /// Its page is out of sight.
    is_covered: bool,
}

impl OrientationRequest {
    fn new(orientation: ScreenOrientation, stood: ScreenOrientation) -> Self {
        Self {
            orientation,
            stood,
            is_turned_over: false,
            is_covered: false,
        }
    }

    /// The way up it names, unless it keeps the screen as it is.
    fn way_up(self) -> Option<ScreenOrientation> {
        match self.asks() {
            ScreenOrientation::Current => None,
            way_up => Some(way_up),
        }
    }

    /// What the window is asked for it.
    fn asks(self) -> ScreenOrientation {
        match self.orientation {
            ScreenOrientation::Current if self.is_turned_over => self.stood,
            orientation => orientation,
        }
    }
}

/// The holds on a window's orientation, and what the window was last asked for
/// them.
#[derive(Default)]
pub(super) struct OrientationHolds {
    /// The one that decides is the last that is not covered.
    holds: RefCell<Vec<(u64, OrientationRequest)>>,
    taken: Cell<u64>,
    /// The [`WindowCommand::HoldOrientation`] the window took last.
    asked: Cell<Option<ScreenOrientation>>,
}

impl OrientationHolds {
    /// The hold that decides.
    fn deciding(&self) -> Option<(u64, OrientationRequest)> {
        let holds = self.holds.borrow();
        holds.iter().rfind(|hold| !hold.1.is_covered).copied()
    }

    fn decides(&self, id: u64) -> bool {
        self.deciding().is_some_and(|hold| hold.0 == id)
    }

    fn wanted_by(&self, id: u64) -> Option<OrientationRequest> {
        let holds = self.holds.borrow();
        holds.iter().find(|hold| hold.0 == id).map(|hold| hold.1)
    }

    fn set(&self, id: u64, orientation_request: OrientationRequest) {
        let mut holds = self.holds.borrow_mut();
        if let Some(hold) = holds.iter_mut().find(|hold| hold.0 == id) {
            hold.1 = orientation_request;
        }
    }

    /// Whether the hold was in sight until now.
    fn cover(&self, id: u64) -> bool {
        let mut holds = self.holds.borrow_mut();
        let hold = holds.iter_mut().find(|hold| hold.0 == id);
        hold.is_some_and(|hold| !std::mem::replace(&mut hold.1.is_covered, true))
    }

    /// A covered hold becomes the newest, on a screen that `stands` that way.
    fn uncover(&self, id: u64, stands: ScreenOrientation) {
        let mut holds = self.holds.borrow_mut();
        let covered = |hold: &(u64, OrientationRequest)| hold.0 == id && hold.1.is_covered;
        if let Some(at) = holds.iter().position(covered) {
            let (id, mut orientation_request) = holds.remove(at);
            orientation_request.is_covered = false;
            if !orientation_request.is_turned_over {
                orientation_request.stood = stands;
            }
            holds.push((id, orientation_request));
        }
    }

    /// The screen is turned for the hold `by`: the others keep the way up they
    /// had.
    fn turn_over_all_but(&self, by: u64) {
        let mut holds = self.holds.borrow_mut();
        for (_, wanted) in holds.iter_mut().filter(|hold| hold.0 != by) {
            wanted.is_turned_over = true;
        }
    }
}

impl Shared {
    /// Whether the window may be asked for `orientation` at all.
    fn admits_orientation(&self, orientation: ScreenOrientation) -> Result<(), SubmitError> {
        if self.closed.get() {
            return Err(SubmitError::Closed);
        }
        let _supported = WindowCommand::HoldOrientation(Some(orientation))
            .admit(&self.control.state().capabilities)?;
        Ok(())
    }

    /// Which way up the content is now.
    fn stands(&self) -> ScreenOrientation {
        let content = self.control.state().content_size;
        if content.width() > content.height() {
            ScreenOrientation::Landscape
        } else {
            ScreenOrientation::Portrait
        }
    }

    /// Whether the window was last asked to turn the screen some way up.
    fn is_turned(&self) -> bool {
        matches!(
            self.orientation.asked.get(),
            Some(ScreenOrientation::Portrait | ScreenOrientation::Landscape)
        )
    }

    /// Ask the window for what the newest hold in sight wants, where it was
    /// asked for something else last.
    ///
    /// # Errors
    /// What the control refuses with; the next change of the holds asks again.
    fn ask_for_the_orientation(&self) -> Result<(), SubmitError> {
        let deciding = self.orientation.deciding();
        let wanted = deciding.map(|hold| hold.1.asks());
        let asked = self.orientation.asked.get();
        if self.closed.get() || asked == wanted {
            return Ok(());
        }
        self.orientation.asked.set(wanted);
        self.control
            .submit(WindowCommand::HoldOrientation(wanted))
            .inspect_err(|_| self.orientation.asked.set(asked))?;
        if let Some((id, _)) = deciding.filter(|hold| hold.1.way_up().is_some()) {
            self.orientation.turn_over_all_but(id);
        }
        Ok(())
    }
}

impl WindowHandle {
    /// Hold the screen in `orientation` while the returned hold lives: a film
    /// on its side, a game that is steered by tilting the device.
    ///
    /// The newest hold decides; once it is dropped, the one before it does, with
    /// the way up its page had where it holds the screen as it is, and with none
    /// left the screen turns as the application's package says. The
    /// widget `HoldOrientation` of `flui-widgets` keeps one for as long as its
    /// child is shown.
    ///
    /// The window asks its system after this returns, and the system may not
    /// follow: a large display of Android turns for nobody, a browser only for
    /// a page that is [fullscreen](Self::enter_fullscreen). The size of the
    /// content says what came of it.
    ///
    /// # Errors
    /// [`SubmitError::Admission`] with
    /// [`Unsupported`](flui_platform::AdmissionError::Unsupported) where the
    /// window's screen is not turned
    /// ([`WindowCapabilities::turns_screen`](flui_platform::WindowCapabilities::turns_screen),
    /// [`locks_orientation`](flui_platform::WindowCapabilities::locks_orientation)
    /// for [`ScreenOrientation::Current`]), as on every desktop;
    /// [`SubmitError::Closed`] once the window has closed.
    pub fn hold_orientation(
        &self,
        orientation: ScreenOrientation,
    ) -> Result<OrientationHold, SubmitError> {
        let shared = self.open()?;
        shared.admits_orientation(orientation)?;
        let id = shared.orientation.taken.get();
        shared.orientation.taken.set(id + 1);
        let orientation_request = OrientationRequest::new(orientation, shared.stands());
        shared
            .orientation
            .holds
            .borrow_mut()
            .push((id, orientation_request));
        let hold = OrientationHold {
            shared: Rc::downgrade(&shared),
            id,
        };
        shared.ask_for_the_orientation()?;
        Ok(hold)
    }
}
