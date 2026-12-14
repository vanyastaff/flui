//! Opening a window beyond the first from code that holds the capability
//! (ADR-0446).
//!
//! [`Windows`] is the capability, acquired with
//! [`LifecycleContext::windows`](crate::LifecycleContext::windows) in a
//! lifecycle hook. [`Windows::open`] admits an open at once and returns the
//! [`OpenWindow`] that owns the window from that call: its [`OpenState`] moves
//! from [`Opening`](OpenState::Opening) to [`Open`](OpenState::Open),
//! [`Failed`](OpenState::Failed) or [`Closed`](OpenState::Closed), and
//! dropping it asks the window to close.
//!
//! The rules live once, in the loop's [`WindowTable`]: the state, what a drop
//! does, the bound of [`WindowTable::MAX_OPEN`] windows and the hand-off of a
//! window its opener let go. A host implements [`WindowHost`] to create and
//! destroy native windows and reports back through the table's
//! [`installed`](WindowTable::installed), [`failed`](WindowTable::failed) and
//! [`closed`](WindowTable::closed). Every type is owner-thread state
//! (ADR-0266), so none of them is `Send` and nothing here is locked.

use std::error::Error;
use std::fmt;
use std::future::Future;
use std::num::NonZeroU64;
use std::pin::Pin;
use std::rc::{Rc, Weak};
use std::task::{Context, Poll};

use flui_foundation::PresentationAddress;
use flui_foundation::panic::commit;
use flui_platform::WindowExtent;
use flui_platform::window::os_options::OsWindowOptions;

use crate::view::{BoxedView, View, ViewExt};
use crate::window_handle::WindowHandle;

mod table;

pub use table::WindowTable;
use table::{Entry, Keeper};

/// The native window [`Windows::open`] creates: its title, initial content
/// size and the options of each operating system (ADR-0254).
///
/// A description: assembled with [`NewWindow::new`] and its builders, read
/// back by a host through its fields.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct NewWindow {
    /// The window's title.
    pub title: String,
    /// The initial content size, in logical pixels.
    pub size: WindowExtent,
    /// What the window is created with on each operating system that has
    /// options of its own.
    pub os_options: OsWindowOptions,
}

impl NewWindow {
    /// A window with the title, size and options a
    /// [`WindowOptions`](flui_platform::WindowOptions) has by default.
    #[must_use]
    pub fn new() -> Self {
        let defaults = flui_platform::WindowOptions::default();
        Self {
            title: defaults.title,
            size: defaults.size,
            os_options: defaults.os_options,
        }
    }

    /// Set the title.
    #[must_use]
    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = title.into();
        self
    }

    /// Set the initial content size, in logical pixels.
    #[must_use]
    pub fn size(mut self, size: WindowExtent) -> Self {
        self.size = size;
        self
    }

    /// Set what the window is created with on each operating system.
    #[must_use]
    pub fn options(mut self, os_options: OsWindowOptions) -> Self {
        self.os_options = os_options;
        self
    }
}

impl Default for NewWindow {
    fn default() -> Self {
        Self::new()
    }
}

/// Why a window did not open, at admission or later.
///
/// Owner-thread state: a cause is shared as an `Rc`, so the error is cheap to
/// clone into every read of [`OpenWindow::state`] and stays on the owner
/// thread.
#[derive(Debug, Clone, thiserror::Error)]
#[non_exhaustive]
pub enum OpenError {
    /// The application's loop has shut down.
    #[error("the application's loop has shut down")]
    LoopGone,
    /// The application is quitting: a new open is refused, and a quit cancels
    /// an open still pending.
    #[error("the application is quitting")]
    Quitting,
    /// [`WindowTable::MAX_OPEN`] windows are open or opening already.
    #[error("{} windows are open or opening already", WindowTable::MAX_OPEN)]
    TooMany,
    /// The native window could not be created.
    #[error("the native window could not be created: {0}")]
    Native(Rc<dyn Error>),
    /// The window's renderer could not be created.
    #[error("the window's renderer could not be created: {0}")]
    Renderer(Rc<dyn Error>),
    /// The window's root could not be mounted.
    #[error("the window's root could not be mounted: {0}")]
    Mount(Rc<dyn Error>),
    /// The window's root or the host's installer panicked, with the panic's
    /// text.
    #[error("the window's root or its installer panicked: {0}")]
    Panicked(String),
}

/// Where an opened window stands.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum OpenState {
    /// Admitted; the host has not installed the window yet.
    Opening,
    /// The window is on screen with its root mounted.
    Open,
    /// The window did not open, for this cause.
    Failed(OpenError),
    /// The window opened and has closed, or its open was cancelled.
    Closed,
}

impl OpenState {
    /// Whether the window is on screen.
    #[must_use]
    pub fn is_open(&self) -> bool {
        matches!(self, Self::Open)
    }
}

/// The identity of one admitted open, which the host names in its answers to
/// the [`WindowTable`]. Minted by the table and never issued again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OpenTicket(NonZeroU64);

/// The host seam of the window table: what a host implements to create and
/// destroy native windows (ADR-0446).
///
/// The table calls it on the owner thread with none of its state borrowed,
/// so a host may answer synchronously from inside any call, through
/// [`WindowTable::installed`], [`failed`](WindowTable::failed) and
/// [`closed`](WindowTable::closed), and may open or drop windows there.
/// The table holds its host strongly: a host that holds the table does so
/// through a [`Weak`], or the two never drop.
pub trait WindowHost {
    /// Admit an open and start it: create the native window `window`
    /// describes and mount `root` in a new UI runtime, then answer `ticket`
    /// with [`WindowTable::installed`] or [`WindowTable::failed`].
    ///
    /// # Errors
    ///
    /// The refusals the host decides at admission:
    /// [`OpenError::LoopGone`] once its loop shut down and
    /// [`OpenError::Quitting`] while the application quits. Nothing opens
    /// then, and the table keeps no record of `ticket`.
    fn open(&self, ticket: OpenTicket, window: NewWindow, root: BoxedView)
    -> Result<(), OpenError>;

    /// Cancel the open of `ticket`, whose owner let it go. `true` when its
    /// installation had not begun and nothing will appear; `false` when it
    /// continues, and is then answered as any open is.
    fn cancel(&self, ticket: OpenTicket) -> bool;

    /// Ask the window at `address` to close, through its close guard and the
    /// application's close-request handler, either of which may keep it
    /// open. Its close is reported with [`WindowTable::closed`].
    fn ask_close(&self, address: PresentationAddress);

    /// Close the window at `address` without asking. Its close is reported
    /// with [`WindowTable::closed`].
    fn close_now(&self, address: PresentationAddress);
}

/// The capability to open windows: a weak reference to the loop's
/// [`WindowTable`], as a [`WindowHandle`] is to one window.
///
/// Acquired with [`LifecycleContext::windows`](crate::LifecycleContext::windows)
/// in `create_state`, `init_state` or `did_change_dependencies`, never in
/// `build`, and moved into the callback that opens a window. Owner-thread
/// only.
#[derive(Clone)]
pub struct Windows {
    table: Weak<WindowTable>,
}

impl fmt::Debug for Windows {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Windows")
            .field("loop_up", &(self.table.strong_count() > 0))
            .finish()
    }
}

impl Windows {
    /// The capability over `table`, for the host that keeps the table.
    #[must_use]
    pub fn new(table: &Rc<WindowTable>) -> Self {
        Self {
            table: Rc::downgrade(table),
        }
    }

    /// Open a window described by `window` with `root` as its content, in a
    /// UI runtime of its own (ADR-0266).
    ///
    /// The open is admitted before this returns; whether the window then
    /// opens shows in the returned [`OpenWindow`]'s state. Dropping that
    /// guard asks the window to close: [`OpenWindow::detach`] keeps it.
    ///
    /// # Errors
    ///
    /// [`OpenError::LoopGone`] once the loop's table is gone,
    /// [`OpenError::TooMany`] while [`WindowTable::MAX_OPEN`] windows are
    /// open or opening, and the host's own refusals
    /// ([`WindowHost::open`]).
    ///
    /// # Panics
    ///
    /// Resumes a panic of the host's [`WindowHost::open`], after the open's
    /// record is removed.
    #[must_use = "dropping the OpenWindow asks its window to close; `detach` keeps it"]
    pub fn open(&self, window: NewWindow, root: impl View) -> Result<OpenWindow, OpenError> {
        let table = self.table.upgrade().ok_or(OpenError::LoopGone)?;
        let entry = table.admit(window, root.boxed())?;
        Ok(OpenWindow {
            entry,
            table: Rc::downgrade(&table),
        })
    }
}

/// How a window its opener lets go is closed once it is open.
#[derive(Clone, Copy)]
enum Release {
    /// Asked through the window's close guard and close-request handler.
    Ask,
    /// Closed without asking.
    Now,
}

/// The owner of one window opened through [`Windows::open`], from the call
/// that opened it.
///
/// Dropping it asks the window to close: an open whose installation had not
/// begun is cancelled and nothing appears, an open already installing closes
/// once it is open, and an open window is asked through its close guard and
/// the application's close-request handler, which may keep it. A window kept
/// that way, or one let go with [`detach`](Self::detach), stays with the loop
/// until it closes. Owner-thread only.
#[must_use = "dropping the OpenWindow asks its window to close; `detach` keeps it"]
pub struct OpenWindow {
    entry: Rc<Entry>,
    table: Weak<WindowTable>,
}

impl fmt::Debug for OpenWindow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenWindow")
            .field("ticket", &self.entry.ticket)
            .field("state", &self.state())
            .finish_non_exhaustive()
    }
}

impl OpenWindow {
    /// Where the window stands now.
    #[must_use]
    pub fn state(&self) -> OpenState {
        self.entry.record.borrow().state.clone()
    }

    /// A future that resolves at the first change of
    /// [`state`](Self::state) after it was taken. Owner-thread only.
    ///
    /// Take the future first, then read the state: a change between the two
    /// still resolves it.
    pub fn changed(&self) -> OpenChanged {
        let taken_at = self.entry.record.borrow().changes;
        OpenChanged {
            entry: Rc::clone(&self.entry),
            taken_at,
            waiter: None,
        }
    }

    /// The window's handle, while it is [`Open`](OpenState::Open).
    #[must_use]
    pub fn handle(&self) -> Option<WindowHandle> {
        self.entry.record.borrow().handle.clone()
    }

    /// The window's address, while it is [`Open`](OpenState::Open).
    #[must_use]
    pub fn address(&self) -> Option<PresentationAddress> {
        self.entry.record.borrow().address
    }

    /// Close the window without asking its close guard or the application's
    /// close-request handler, for an owner that has decided. An open whose
    /// installation had not begun is cancelled; one already installing
    /// closes once it is open.
    pub fn close_now(self) {
        self.let_go(Release::Now);
    }

    /// Give the window to the loop, to stay until the user closes it.
    pub fn detach(self) {
        commit(&self.entry.record, |record, _| {
            if record.keeper == Keeper::Opener {
                record.keeper = Keeper::Loop;
            }
        });
    }

    fn let_go(&self, release: Release) {
        if let Some(table) = self.table.upgrade() {
            table.let_go(&self.entry, release);
        }
    }
}

impl Drop for OpenWindow {
    fn drop(&mut self) {
        self.let_go(Release::Ask);
    }
}

/// Resolves at the next change of an [`OpenWindow`]'s state; see
/// [`OpenWindow::changed`]. Owner-thread only.
#[must_use = "a future does nothing unless polled"]
pub struct OpenChanged {
    entry: Rc<Entry>,
    /// The record's change count when the future was taken.
    taken_at: u64,
    /// This future's place among the record's waiters, once it registered.
    waiter: Option<NonZeroU64>,
}

impl fmt::Debug for OpenChanged {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenChanged").finish_non_exhaustive()
    }
}

impl Future for OpenChanged {
    type Output = ();

    fn poll(self: Pin<&mut Self>, ctx: &mut Context<'_>) -> Poll<()> {
        let this = self.get_mut();
        {
            let record = this.entry.record.borrow();
            if record.changes > this.taken_at {
                return Poll::Ready(());
            }
            if record.waits_with(this.waiter, ctx.waker()) {
                return Poll::Pending;
            }
        }
        // Cloning a waker runs its owner's code, so it happens with the
        // record released; a change it causes is read again below.
        let waker = ctx.waker().clone();
        let taken_at = this.taken_at;
        let waiter = &mut this.waiter;
        commit(&this.entry.record, |record, outbox| {
            if record.changes > taken_at {
                outbox.release(waker);
                return Poll::Ready(());
            }
            *waiter = Some(record.wait(*waiter, waker, outbox));
            Poll::Pending
        })
    }
}

impl Drop for OpenChanged {
    fn drop(&mut self) {
        if let Some(waiter) = self.waiter {
            commit(&self.entry.record, |record, outbox| {
                record.stop_waiting(waiter, outbox);
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static_assertions::assert_not_impl_any!(Windows: Send, Sync);
    static_assertions::assert_not_impl_any!(OpenWindow: Send, Sync);
    static_assertions::assert_not_impl_any!(WindowTable: Send, Sync);
    static_assertions::assert_not_impl_any!(OpenChanged: Send, Sync);
    static_assertions::assert_not_impl_any!(OpenError: Send, Sync);
}
