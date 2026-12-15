//! The desktop runner's side of the window table (ADR-0446): the loop keeps
//! one [`WindowTable`], every UI runtime's widgets reach it through
//! `LifecycleContext::windows`, and the launch callbacks get it beside what
//! they get today.
//!
//! The table's rules (the state, a drop, the bound, the hand-off to the loop)
//! are `flui-view`'s; this file only maps its calls onto the runner's
//! secondary-window machinery (`secondary_window`: the reservation, the
//! native open, the queued completion that installs the window on a later
//! owner turn) and that machinery's outcome onto
//! [`installed`](WindowTable::installed) and [`failed`](WindowTable::failed):
//!
//! - an open waits for the next healthy owner turn, since a widget opens from
//!   a lifecycle hook inside a frame, where the owner platform is not
//!   reachable (ADR-0039 §6); that turn opens a content window with the
//!   loop's configuration, the title, size and options of its [`NewWindow`]
//!   and no remembered placement. Its root waits in a slot the installer
//!   takes it from, so [`WindowHost::cancel`] hands it back until the
//!   installation begins;
//! - an ask is the close a window's own `WindowHandle::request_close` makes,
//!   put to its close guard and the close-request handler for
//!   [`CloseReason::Owner`](flui_view::CloseReason::Owner);
//! - a close without asking is queued as the close a guard let through;
//! - each window that closes reaches [`WindowTable::closed`] from
//!   `close_this_window`, the close every runner window goes through;
//! - a quit fails an open still waiting or installing with
//!   [`OpenError::Quitting`] (`cancel_pending_secondary_windows`) and refuses
//!   a later one with it.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::Arc;

use flui_foundation::PresentationAddress;
use flui_foundation::panic::FirstPanic;
use flui_view::__runtime::{OpenTicket, WindowHost, WindowTable};
use flui_view::{BoxedView, NewWindow, OpenError, Windows};

use super::host::APP_RUNTIME;
use crate::app::{AppConfig, AppWindowError};

/// A root the installer takes when the installation begins, or a cancel
/// takes back before it does.
pub(super) type RootSlot<V> = Rc<RefCell<Option<V>>>;

/// A loop's window table and the runner host behind it.
pub(in crate::app) struct LoopWindows {
    table: Rc<WindowTable>,
    host: Rc<RunnerWindowHost>,
}

impl LoopWindows {
    /// A fresh table over a fresh runner host, for a loop that starts with
    /// the application's `config`.
    pub(super) fn new(config: &AppConfig) -> Self {
        let host = Rc::new(RunnerWindowHost {
            config: config.clone(),
            opens: RefCell::default(),
            waiting: RefCell::default(),
        });
        let table = Rc::new(WindowTable::new(Rc::clone(&host) as Rc<dyn WindowHost>));
        Self { table, host }
    }
}

/// The capability over the loop's table, while a desktop loop runs on this
/// thread.
pub(super) fn loop_windows() -> Option<Windows> {
    APP_RUNTIME.with(|slot| {
        slot.borrow()
            .desktop_loop
            .as_ref()
            .map(|desktop| desktop.windows.table.windows())
    })
}

/// The loop's runner host, while a desktop loop runs on this thread.
fn loop_host() -> Option<Rc<RunnerWindowHost>> {
    APP_RUNTIME.with(|slot| {
        slot.try_borrow().ok().and_then(|runtime| {
            runtime
                .desktop_loop
                .as_ref()
                .map(|desktop| Rc::clone(&desktop.windows.host))
        })
    })
}

/// Tell the loop's table that the window at `address` closed.
pub(super) fn window_closed(address: PresentationAddress) {
    let table = APP_RUNTIME.with(|slot| {
        slot.try_borrow().ok().and_then(|runtime| {
            runtime
                .desktop_loop
                .as_ref()
                .map(|desktop| Rc::clone(&desktop.windows.table))
        })
    });
    if let Some(table) = table {
        table.closed(address);
    }
}

/// Start the native open of every open waiting for an owner turn. Called
/// from a healthy owner turn with no UI runtime checked out; a panic of one
/// open is kept and resumed after the rest started.
pub(super) fn serve_waiting_opens() {
    let Some(host) = loop_host() else {
        return;
    };
    let waiting = std::mem::take(&mut *host.waiting.borrow_mut());
    let mut first = FirstPanic::new();
    for open in waiting {
        // One open's start runs contained; the first failure is kept.
        first.contain(|| open.start());
        first.contain(|| drop(open));
    }
    first.resume();
}

/// Whether an open waits for an owner turn.
pub(super) fn opens_waiting() -> bool {
    loop_host().is_some_and(|host| !host.waiting.borrow().is_empty())
}

/// Fail every open still waiting for an owner turn: the loop quits, or a
/// development restart retires the application that asked for them.
pub(super) fn cancel_waiting_opens() {
    let Some(host) = loop_host() else {
        return;
    };
    let waiting = std::mem::take(&mut *host.waiting.borrow_mut());
    let mut first = FirstPanic::new();
    for open in waiting {
        // The table's answer runs the wakers of the open's record; contained,
        // the first failure kept.
        first.contain(|| open.answer(Err(AppWindowError::Cancelled)));
        // The root's destructor is user code; contained, the first failure
        // kept.
        first.contain(|| drop(open.root.borrow_mut().take()));
        first.contain(|| drop(open));
    }
    first.resume();
}

/// The runner's [`WindowHost`].
struct RunnerWindowHost {
    /// The configuration the loop started with, which every window opened
    /// through the table takes its runtime settings from. Kept here rather
    /// than read from the main controller, which is leased out while the main
    /// window mounts and gone once a resident application closes it.
    config: AppConfig,
    /// The opens whose installation has not begun, for
    /// [`cancel`](WindowHost::cancel) to find.
    opens: RefCell<Vec<Weak<TableOpen>>>,
    /// The opens admitted since the last owner turn, whose native open that
    /// turn starts.
    waiting: RefCell<Vec<Rc<TableOpen>>>,
}

impl WindowHost for RunnerWindowHost {
    fn open(
        &self,
        ticket: OpenTicket,
        window: NewWindow,
        root: BoxedView,
    ) -> Result<(), OpenError> {
        // A refusal keeps no record in the table, and `root` drops on return.
        let (table, loop_identity) = APP_RUNTIME.with(|slot| {
            let runtime = slot.borrow();
            let desktop = runtime.desktop_loop.as_ref().ok_or(OpenError::LoopGone)?;
            if runtime.quit_notification != crate::app::runtime::QuitNotification::Active {
                return Err(OpenError::Quitting);
            }
            Ok((
                Rc::downgrade(&desktop.windows.table),
                Arc::clone(&runtime.loop_identity),
            ))
        })?;
        let open = Rc::new(TableOpen {
            table,
            ticket,
            root: Rc::new(RefCell::new(Some(root))),
            config: RefCell::new(Some(opened_window_config(self.config.clone(), window))),
            loop_identity,
            answered: Cell::new(false),
        });
        let mut opens = self.opens.borrow_mut();
        opens.retain(|open| open.strong_count() > 0);
        opens.push(Rc::downgrade(&open));
        drop(opens);
        self.waiting.borrow_mut().push(open);
        super::host::ask_owner_turn();
        Ok(())
    }

    fn cancel(&self, ticket: OpenTicket) -> Option<BoxedView> {
        let open = self
            .opens
            .borrow()
            .iter()
            .filter_map(Weak::upgrade)
            .find(|open| open.ticket == ticket)?;
        let root = open.root.borrow_mut().take()?;
        // Cancelled: an open still waiting is never started, the installation
        // of one already started finds no root and discards the window, and
        // nothing answers the table, which forgets the open.
        open.answered.set(true);
        Some(root)
    }

    fn ask_close(&self, address: PresentationAddress) {
        if let Some(handle) = super::window_handle(address) {
            // A window that closed already has nothing left to ask.
            let _closed = handle.request_close();
        }
    }

    fn close_now(&self, address: PresentationAddress) {
        let queues = APP_RUNTIME.with(|slot| Rc::clone(&slot.borrow().window_commands));
        queues.close_due(address);
    }
}

/// The application's configuration for a window it opens through
/// [`Windows`]: its runtime settings and frame, with the title, size and
/// options `window` describes, opened where the system places it and in the
/// normal mode, remembering no placement.
fn opened_window_config(application: AppConfig, window: NewWindow) -> AppConfig {
    let mut config = application;
    config.title = window.title;
    config.size = window.size;
    config.os_options = window.os_options;
    config.min_size = None;
    config.max_size = None;
    config.position = None;
    config.mode = flui_platform::WindowMode::Normal;
    config.placement = None;
    config.storage_dir = None;
    config
}

/// One open through [`Windows`], from its admission until its table hears how
/// it ended.
pub(super) struct TableOpen {
    table: Weak<WindowTable>,
    ticket: OpenTicket,
    root: RootSlot<BoxedView>,
    /// The window's configuration, until its native open starts.
    config: RefCell<Option<AppConfig>>,
    /// The loop the open was admitted on.
    loop_identity: Arc<()>,
    /// Whether the table was answered, or never will be (a cancel).
    answered: Cell<bool>,
}

impl TableOpen {
    /// Start the native open of a waiting open, whose installation answers
    /// the table on a later owner turn; one cancelled while it waited is not
    /// started.
    fn start(self: &Rc<Self>) {
        if self.answered.get() {
            return;
        }
        let Some(config) = self.config.borrow_mut().take() else {
            return;
        };
        let started = super::secondary_window::open_table_window(
            config,
            Rc::clone(&self.root),
            super::secondary_window::Answer::Table(Rc::clone(self)),
        );
        if let Err(error) = started {
            self.answer(Err(error));
        }
    }

    /// Answer the table with how the open ended: installed at the address,
    /// or failed. Only the first answer counts.
    pub(super) fn answer(&self, result: Result<PresentationAddress, AppWindowError>) {
        if self.answered.replace(true) {
            return;
        }
        let Some(table) = self.table.upgrade() else {
            return;
        };
        match result {
            Ok(address) => match super::window_handle(address) {
                Some(handle) => table.installed(self.ticket, address, handle),
                // Closed between its installation and this answer.
                None => table.failed(
                    self.ticket,
                    OpenError::Mount(Rc::new(OpenCancelled::ClosedWhileInstalled)),
                ),
            },
            Err(error) => table.failed(self.ticket, self.open_error(error)),
        }
    }

    /// What the table hears of `error`.
    fn open_error(&self, error: AppWindowError) -> OpenError {
        match error {
            AppWindowError::Native { source } | AppWindowError::Show { source } => {
                OpenError::Native(Rc::new(SharedError(source)))
            }
            AppWindowError::Renderer { source } => {
                OpenError::Renderer(Rc::new(SharedError(source)))
            }
            AppWindowError::Mount { source } => OpenError::Mount(Rc::new(SharedError(source))),
            AppWindowError::FactoryPanicked { message }
            | AppWindowError::InstallerPanicked { message } => {
                OpenError::Panicked(message.to_string())
            }
            AppWindowError::Cancelled | AppWindowError::AdmissionClosed => self.stopped(),
            AppWindowError::NoOwnerLoop => OpenError::LoopGone,
            error @ AppWindowError::UnsupportedPolicy { .. } => OpenError::Native(Rc::new(error)),
        }
    }

    /// Why an open the runner cancelled or refused stopped: the application
    /// quits, or the loop it was admitted on is gone or replaced, or its
    /// window closed before its root was installed.
    fn stopped(&self) -> OpenError {
        // Read with `try_with`: an open the thread's exit drops finds the
        // composition root going.
        APP_RUNTIME
            .try_with(|slot| {
                let Ok(runtime) = slot.try_borrow() else {
                    return OpenError::LoopGone;
                };
                if !runtime.hosts_loop || !Arc::ptr_eq(&runtime.loop_identity, &self.loop_identity)
                {
                    OpenError::LoopGone
                } else if runtime.quit_notification != crate::app::runtime::QuitNotification::Active
                {
                    OpenError::Quitting
                } else {
                    OpenError::Mount(Rc::new(OpenCancelled::ClosedWhileInstalled))
                }
            })
            .unwrap_or(OpenError::LoopGone)
    }
}

impl Drop for TableOpen {
    /// An open the runner dropped without answering (a waiting open its loop
    /// discarded) fails, so its record does not stay `Opening`.
    fn drop(&mut self) {
        if !self.answered.get() {
            self.answer(Err(AppWindowError::Cancelled));
        }
    }
}

/// An open whose window went before its root was installed.
#[derive(Debug, thiserror::Error)]
enum OpenCancelled {
    #[error("the window closed before its root was installed")]
    ClosedWhileInstalled,
}

/// A cause the runner keeps for any thread, shared into the table's
/// owner-thread error.
#[derive(Debug)]
struct SharedError(Arc<dyn std::error::Error + Send + Sync>);

impl std::fmt::Display for SharedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.0, f)
    }
}

impl std::error::Error for SharedError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.0.source()
    }
}
