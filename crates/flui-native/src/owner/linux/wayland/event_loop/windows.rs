//! The windows a loop holds, by identity, and what the loop asks of each.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_platform::capability::{ForwardToken, WayBack};
use flui_platform::{WindowId, WindowIdMint};
use web_time::Instant;

use crate::owner::OpenWindowError;
use crate::owner::frame_hold::FrameHold;
use crate::owner::linux::wayland::activation::ActivationToken;
use crate::owner::panic_boundary::contain_owner_callback;
use crate::owner::window_roster::{Walk, WindowRoster};

/// What the loop asks of a window it holds: the window feature's
/// (`window::linux::wayland`), which implements it.
pub(crate) trait LoopWindow {
    /// Carry out what the compositor and other threads asked of the
    /// window since the last turn: acknowledge a configure, publish the
    /// state, ask about a close and deliver a frame that is due. Calls the
    /// window's handler; the loop calls it with none of its locks held.
    fn settle(&self);

    /// When the loop turns next for the window, `now` or before for one that has work now: to
    /// deliver the frame it was asked for, at its time or once its wait for a frame callback
    /// that has not come is given up (a present that was skipped never commits the callback it
    /// armed); or to commit a configure that no frame took up.
    fn frame_wait(&self, now: Instant) -> Option<Instant>;

    /// What holds back a frame asked of the window at `now`.
    fn frame_hold(&self, now: Instant) -> FrameHold;

    /// When the window stops waiting for the compositor to carry out a
    /// mode change it asked for: the turn after it publishes what the
    /// window reads.
    fn mode_due(&self) -> Option<Instant>;

    /// A wake deadline came due: ask the window for a frame.
    fn request_frame(&self);

    /// The loop ends: let go of the window's handler and its surface.
    fn release(&self);

    /// Another instance of the application was launched and handed its
    /// launch over: come forward with `token`, the one its launcher gave
    /// it, or, without one, a token for the last user input.
    fn activate_forwarded(&self, token: Option<ActivationToken>);
}

/// The windows a loop holds, by identity, on the owner thread, which
/// alone holds the table (ADR-0327 §5).
pub(crate) struct WindowTable {
    pub(super) windows: WindowRoster<dyn LoopWindow>,
    /// The window the compositor activated last, whether or not it still
    /// is: the one a forwarded launch brings forward.
    last_active: Cell<Option<WindowId>>,
    /// The last window closed since the loop last looked: it asks the
    /// application's exit policy.
    emptied: Cell<bool>,
    /// Issues the id of every window, never one twice.
    ids: WindowIdMint,
    /// The activation token the process was launched with, until the
    /// first window is held.
    launch_token: RefCell<Option<ActivationToken>>,
    /// What the desktop gave the application to come forward with, by a service of
    /// its own.
    way_back: RefCell<WayBack>,
}

impl WindowTable {
    /// A table whose first window takes `launch_token`.
    pub(super) fn new(launch_token: Option<ActivationToken>) -> Self {
        Self {
            windows: WindowRoster::default(),
            last_active: Cell::new(None),
            emptied: Cell::new(false),
            ids: WindowIdMint::new(),
            launch_token: RefCell::new(launch_token),
            way_back: RefCell::default(),
        }
    }

    pub(super) fn keep_way_back(&self, way_back: WayBack) {
        self.way_back.replace(way_back);
    }

    /// The token a window comes forward with now, where the user chose something of
    /// the application's outside its windows a moment ago; once for each choice.
    pub(crate) fn take_forward(&self) -> Option<ActivationToken> {
        match self.way_back.borrow().take_forward(Instant::now())? {
            ForwardToken::Activation(token) => Some(ActivationToken::new(token)),
            _ => None,
        }
    }

    /// An identity no window of this loop had.
    ///
    /// # Errors
    ///
    /// [`OpenWindowError::IdsExhausted`] once the space is used up, never
    /// wrapped onto a window something still names.
    pub(super) fn issue(&self) -> Result<WindowId, OpenWindowError> {
        Ok(self.ids.next()?)
    }

    /// Hold `window` as `id`. The first window held is given the
    /// activation token the process was launched with; a window refused
    /// leaves it for the next.
    pub(super) fn register(
        &self,
        id: WindowId,
        window: Rc<dyn LoopWindow>,
    ) -> Result<Option<ActivationToken>, OpenWindowError> {
        match self.windows.add(id, window) {
            Ok(()) => Ok(self.launch_token.borrow_mut().take()),
            Err(refused) => {
                // Its drop may release what its handler held.
                contain_owner_callback(|| drop(refused));
                Err(OpenWindowError::Backend {
                    message: format!("the Wayland loop already held a window as {id:?}"),
                })
            }
        }
    }

    /// Let go of the window `id`, which closed. When it was the last, the
    /// loop asks the application's exit policy on its next turn.
    pub(crate) fn forget(&self, id: WindowId) {
        let window = self.windows.remove(id);
        if window.is_some() && self.windows.is_empty() {
            self.emptied.set(true);
        }
        // The window's own drop may release what its handler held.
        contain_owner_callback(|| drop(window));
    }

    /// The compositor activated window `id`, or took the activation away.
    pub(crate) fn activation(&self, id: WindowId, activated: bool) {
        if activated {
            self.last_active.set(Some(id));
        }
    }

    /// Another instance handed its launch over: bring forward the window
    /// activated last, or another one it still holds, with `token`.
    /// Before the first window is held, `token` waits for it in place of
    /// the launch's own, which the compositor may since have expired.
    pub(crate) fn activate_forwarded(&self, token: Option<ActivationToken>) {
        let window = self
            .last_active
            .get()
            .and_then(|id| self.windows.get(id))
            .or_else(|| self.windows.find(|_| true));
        match window {
            // Called with the table free: a window may close or open
            // another while it comes forward.
            Some(window) => contain_owner_callback(|| window.activate_forwarded(token)),
            None => {
                if let Some(token) = token {
                    *self.launch_token.borrow_mut() = Some(token);
                }
            }
        }
    }

    /// The windows held now, each reached with the table free: settling one
    /// may open or close others.
    pub(super) fn walk(&self) -> Walk<'_, dyn LoopWindow> {
        self.windows.walk()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.windows.is_empty()
    }

    pub(super) fn take_emptied(&self) -> bool {
        self.emptied.replace(false)
    }
}
