//! The events the platform's features hear on peers' windows: one table per
//! loop, on the owner thread, so one feature never replaces what another
//! selected on a window both hear.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use rustc_hash::FxHashMap;
use x11rb::cookie::VoidCookie;
use x11rb::errors::{ConnectionError, ReplyError};
use x11rb::protocol::xproto::{self, ConnectionExt as _, EventMask};
use x11rb::xcb_ffi::XCBConnection;

use super::{WindowSelection, X11Connection, select_checked};

/// What the platform's features asked to hear of each peer's window
/// ([`X11Connection::is_peers`]) on `connection`: the events selected there
/// are their union.
///
/// One per loop, made on the owner thread and shared as an `Rc` by the
/// features that hear peers (the windows, the drag, the screen's settings) and by the loop, which
/// tells it of each window the server destroyed. Owner-local (ADR-0327 §1):
/// the table is a `RefCell`, so no shared reference to it reaches another
/// thread, and the `Rc` it is handed out in never leaves the thread that
/// made it.
pub(crate) struct PeerWindows {
    connection: Arc<X11Connection>,
    asked: RefCell<FxHashMap<xproto::Window, PeerSelection>>,
}
static_assertions::assert_not_impl_any!(PeerWindows: Sync);

impl std::fmt::Debug for PeerWindows {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PeerWindows").finish_non_exhaustive()
    }
}

impl PeerWindows {
    /// The table of `connection`'s peer windows, empty, for the loop and its
    /// features to share.
    pub(crate) fn new(connection: Arc<X11Connection>) -> Rc<Self> {
        Rc::new(Self {
            connection,
            asked: RefCell::default(),
        })
    }

    /// The connection the table selects on.
    pub(crate) fn connection(&self) -> &Arc<X11Connection> {
        &self.connection
    }

    /// Have `interest` hear `mask` of `window`, a peer's
    /// ([`X11Connection::is_peers`]): the table selects the union of what
    /// every interest asked of the window, so one feature never replaces the
    /// events another hears there (a transfer's requestor that is also the
    /// window manager's). The selection waits for the server's answer
    /// ([`select_checked`]): a window already gone takes every interest's
    /// entry with it ([`PeerHeard::Gone`]), and another failure takes back
    /// what `interest` asked, so the table holds only what the server
    /// selects. Nothing is selected on a window that is no peer's
    /// ([`PeerHeard::NotAPeer`]).
    pub(crate) fn hear_peer(
        &self,
        window: xproto::Window,
        interest: PeerInterest,
        mask: EventMask,
    ) -> PeerHeard {
        if !self.connection.is_peers(window) {
            return PeerHeard::NotAPeer;
        }
        let (before, union) = {
            let mut asked = self.asked.borrow_mut();
            let selection = asked.entry(window).or_default();
            let before = std::mem::replace(selection.slot(interest), u32::from(mask));
            (before, selection.union())
        };
        match select_checked(self.connection.xcb(), window, EventMask::from(union)) {
            WindowSelection::Selected => PeerHeard::Heard,
            WindowSelection::Gone => {
                self.peer_destroyed(window);
                PeerHeard::Gone
            }
            WindowSelection::Failed(error) => {
                let mut asked = self.asked.borrow_mut();
                if let Some(selection) = asked.get_mut(&window) {
                    *selection.slot(interest) = before;
                    if selection.union() == 0 {
                        asked.remove(&window);
                    }
                }
                PeerHeard::Failed(error)
            }
        }
    }

    /// `interest` stops hearing `window`: the table selects what the other
    /// interests still ask of it, and nothing once none does.
    /// [`PeerSelect::Unchanged`] when `interest` heard nothing of it.
    pub(crate) fn forget_peer(
        &self,
        window: xproto::Window,
        interest: PeerInterest,
    ) -> PeerSelect<'_> {
        let union = {
            let mut asked = self.asked.borrow_mut();
            if let Some(selection) = asked.get_mut(&window)
                && std::mem::take(selection.slot(interest)) != 0
            {
                let union = selection.union();
                if union == 0 {
                    asked.remove(&window);
                }
                Some(union)
            } else {
                None
            }
        };
        match union {
            Some(union) => PeerSelect::Sent(self.select_on_peer(window, union)),
            None => PeerSelect::Unchanged,
        }
    }

    /// The server destroyed `window`: whatever any interest asked of it is
    /// gone with it, and nothing is selected (the window is not there).
    pub(crate) fn peer_destroyed(&self, window: xproto::Window) {
        self.asked.borrow_mut().remove(&window);
    }

    fn select_on_peer(
        &self,
        window: xproto::Window,
        mask: u32,
    ) -> Result<VoidCookie<'_, XCBConnection>, ConnectionError> {
        self.connection.xcb().change_window_attributes(
            window,
            &xproto::ChangeWindowAttributesAux::new().event_mask(EventMask::from(mask)),
        )
    }
}

/// What became of a request to stop hearing a peer's window
/// ([`PeerWindows::forget_peer`]).
pub(crate) enum PeerSelect<'c> {
    /// The connection's new mask on the window: the request's cookie, or the
    /// connection's failure to send it.
    Sent(Result<VoidCookie<'c, XCBConnection>, ConnectionError>),
    /// Nothing to select: the interest that stops hearing the window heard
    /// nothing of it.
    Unchanged,
}

/// What became of a request to hear a peer's window
/// ([`PeerWindows::hear_peer`]).
#[derive(Debug)]
pub(crate) enum PeerHeard {
    /// The server selects what the interest asked, beside the others.
    Heard,
    /// The window is not there: whatever any interest asked of it is gone
    /// from the table.
    Gone,
    /// The selection failed otherwise; what the interest asked is taken
    /// back.
    Failed(ReplyError),
    /// Nothing selected: the window is the root or the connection's own.
    NotAPeer,
}

/// Which of the platform's features hears a peer's window
/// ([`PeerWindows::hear_peer`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PeerInterest {
    /// The window of the screen's settings manager, whose settings and end
    /// the preferences hear.
    SettingsManager,
    /// The window manager's own window, whose end the windows hear.
    WindowManager,
    /// A transfer's `INCR` requestor, whose property deletions and end the
    /// drag hears.
    Transfer,
    /// The source of a drag over the windows, or of a drop one of them took
    /// and has not concluded, whose end the drag hears.
    DropSource,
}

/// What each [`PeerInterest`] asked to hear of one peer window.
#[derive(Debug, Default, Clone, Copy)]
struct PeerSelection {
    settings_manager: u32,
    window_manager: u32,
    transfer: u32,
    drop_source: u32,
}

impl PeerSelection {
    /// What `interest` asked.
    fn slot(&mut self, interest: PeerInterest) -> &mut u32 {
        match interest {
            PeerInterest::SettingsManager => &mut self.settings_manager,
            PeerInterest::WindowManager => &mut self.window_manager,
            PeerInterest::Transfer => &mut self.transfer,
            PeerInterest::DropSource => &mut self.drop_source,
        }
    }

    /// What every interest asked: the mask the table selects.
    fn union(self) -> u32 {
        let Self {
            settings_manager,
            window_manager,
            transfer,
            drop_source,
        } = self;
        settings_manager | window_manager | transfer | drop_source
    }
}
