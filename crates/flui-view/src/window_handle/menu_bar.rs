//! A window's menus in the system's own menu bar ([`WindowHandle::claim_menu_bar`]).

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use flui_foundation::panic::FirstPanic;
use flui_platform::menu::{MenuBarEvent, MenuBarPicture, MenuEntryId};
use flui_platform::{SubmitError, WindowCommand};

use super::{Shared, WindowHandle, WindowSource};

/// A window's menus in the system's menu bar for as long as this lives
/// ([`WindowHandle::claim_menu_bar`]). Does not retain the window.
#[must_use = "dropping it takes the menus out of the bar"]
pub struct WindowMenuBar {
    shared: Weak<Shared>,
    claim: Rc<Claim>,
}

impl std::fmt::Debug for WindowMenuBar {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WindowMenuBar").finish_non_exhaustive()
    }
}

/// One owner of the bar.
struct Claim {
    heard: Box<dyn Fn(MenuBarEvent)>,
    is_enabled: Box<dyn Fn(MenuEntryId) -> bool>,
    /// What it has to show, once it has anything.
    picture: RefCell<Option<MenuBarPicture>>,
}

/// Who has claimed the bar of a window, the last at the back: that one's menus
/// are shown, and those before it come back as it goes.
#[derive(Default)]
pub(super) struct MenuBarClaims {
    claims: RefCell<Vec<Rc<Claim>>>,
    /// Whether the window was given menus last, or none.
    is_shown: Cell<bool>,
}

impl MenuBarClaims {
    fn current(&self) -> Option<Rc<Claim>> {
        self.claims.borrow().last().cloned()
    }

    /// Forget every claim, one at a time: what a callback holds is the application's.
    pub(super) fn release(&self, first: &mut FirstPanic) {
        for claim in self.claims.take() {
            first.contain(|| drop(claim));
        }
    }
}

impl Shared {
    /// Give the window the menus of its current claim.
    fn show_menu_bar(&self) -> Result<(), SubmitError> {
        if self.closed.get() {
            return Err(SubmitError::Closed);
        }
        let claim = self.menu_bar.current();
        let picture = claim.and_then(|claim| claim.picture.borrow().clone());
        let shows = picture.is_some();
        if !shows && !self.menu_bar.is_shown.get() {
            return Ok(());
        }
        let command = WindowCommand::MenuBar(picture.map(Box::new));
        self.control.submit(command)?;
        self.menu_bar.is_shown.set(shows);
        Ok(())
    }
}

impl WindowMenuBar {
    /// Show `picture` in the bar while the user works in this window, in place
    /// of the one before. A picture equal to that one is not sent again.
    ///
    /// # Errors
    /// What the window refuses the command with; the next picture is then sent
    /// though it is equal.
    pub fn show(&self, picture: MenuBarPicture) -> Result<(), SubmitError> {
        let shared = self.shared.upgrade().ok_or(SubmitError::Closed)?;
        if shared.closed.get() {
            return Err(SubmitError::Closed);
        }
        if self.claim.picture.borrow().as_ref() == Some(&picture) {
            return Ok(());
        }
        self.claim.picture.replace(Some(picture));
        let current = shared.menu_bar.current();
        if !current.is_some_and(|current| Rc::ptr_eq(&current, &self.claim)) {
            return Ok(());
        }
        shared.show_menu_bar().inspect_err(|_| {
            self.claim.picture.replace(None);
        })
    }
}

impl Drop for WindowMenuBar {
    fn drop(&mut self) {
        let Some(shared) = self.shared.upgrade() else {
            return;
        };
        let was_current = {
            let mut claims = shared.menu_bar.claims.borrow_mut();
            let place = claims
                .iter()
                .position(|claim| Rc::ptr_eq(claim, &self.claim));
            // `self` keeps the claim, so nothing of the application is dropped here.
            place.is_some_and(|place| {
                claims.remove(place);
                place == claims.len()
            })
        };
        if was_current && let Err(error) = shared.show_menu_bar() {
            tracing::debug!(%error, "the menus of a bar that is gone stay with their window");
        }
    }
}

impl WindowHandle {
    /// Put menus into the system's own menu bar, shown there while the user
    /// works in this window (macOS), from the first
    /// [`show`](WindowMenuBar::show) until the returned value is dropped. The
    /// widget `MenuBar` of `flui-widgets` does, and puts them into the window
    /// where the system has no such bar.
    ///
    /// `heard` runs on the owner thread, in order with the input, with what the
    /// user does there. `is_enabled` answers whether an entry can be chosen as the
    /// system opens its menu; it is asked inside the system's own call, so it only
    /// reads. While the application runs a handler the system is told no without
    /// asking.
    ///
    /// Where the bar was claimed before, the newer claim's menus are shown until it
    /// is dropped.
    ///
    /// # Errors
    /// [`SubmitError::Admission`] with
    /// [`Unsupported`](flui_platform::AdmissionError::Unsupported) where the system
    /// has no such bar
    /// ([`WindowCapabilities::menu_bar`](flui_platform::WindowCapabilities::menu_bar)),
    /// [`SubmitError::Closed`] once the window has closed.
    pub fn claim_menu_bar(
        &self,
        heard: impl Fn(MenuBarEvent) + 'static,
        is_enabled: impl Fn(MenuEntryId) -> bool + 'static,
    ) -> Result<WindowMenuBar, SubmitError> {
        let shared = self.open()?;
        let capabilities = shared.control.state().capabilities;
        let _supported = WindowCommand::MenuBar(None).admit(&capabilities)?;
        let claim = Rc::new(Claim {
            heard: Box::new(heard),
            is_enabled: Box::new(is_enabled),
            picture: RefCell::new(None),
        });
        shared.menu_bar.claims.borrow_mut().push(Rc::clone(&claim));
        Ok(WindowMenuBar {
            shared: Rc::downgrade(&shared),
            claim,
        })
    }
}

impl WindowSource {
    /// The user did `event` in the system's menu bar while it showed this
    /// window's menus: tell whose they are. Nobody, once the window closed.
    pub fn menu_bar(&self, event: MenuBarEvent) {
        let claim = self.shared.menu_bar.current();
        let Some(claim) = claim.filter(|_| !self.shared.closed.get()) else {
            tracing::debug!(?event, "nobody has the menus the user was in any more");
            return;
        };
        (claim.heard)(event);
    }

    /// Whether entry `id` of the window's menus in the system's bar can be
    /// chosen now.
    #[must_use]
    pub fn is_menu_entry_enabled(&self, id: MenuEntryId) -> bool {
        let claim = self.shared.menu_bar.current();
        let claim = claim.filter(|_| !self.shared.closed.get());
        claim.is_some_and(|claim| (claim.is_enabled)(id))
    }
}
