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
//! - an admitted open holds a window reservation from its admission, so
//!   `ExitPolicy::OnLastWindowClosed` does not end the loop before the open
//!   is installed or fails;
//! - an open waits for the next healthy owner turn, since a widget opens from
//!   a lifecycle hook inside a frame, where the owner platform is not
//!   reachable (ADR-0039 §6); that turn opens a content window with the
//!   loop's configuration, the title, size and options of its [`NewWindow`]
//!   and no remembered placement. Its root waits in a slot the installer
//!   takes it from, so [`WindowHost::cancel`] hands it back until the
//!   installation begins;
//! - an installed window is answered at the owner turn after its first frame,
//!   as the headless host answers after its first pump: `failed` with
//!   [`OpenError::Panicked`] and closed when its tree recovered from a panic
//!   while its root mounted, or a render object's paint panicked in that
//!   frame ([`FirstMount`]), `installed` otherwise, and
//!   `installed` then `closed` when it closed before that turn. That frame is
//!   the first wake that pumps the window's UI runtime, whether the pump
//!   returns or panics; a wake whose frames are off (the window hidden,
//!   paused or detached), whose gate skips or whose gate panics answers
//!   nothing. A scene plugin that draws the window in place of its widget
//!   frame (ADR-0391) answers the open at its first scene, since no widget
//!   frame runs while the plugin draws: `installed`, unless a panic
//!   the tree recovered from was reported before it;
//! - an ask is the close a window's own `WindowHandle::request_close` or `request_user_close` makes,
//!   put to its close guard and the close-request handler for the asker's reason,
//!   [`CloseReason::Owner`](flui_view::CloseReason::Owner) or [`CloseReason::User`](flui_view::CloseReason::User);
//! - a close without asking is queued as the close a guard let through;
//! - each window that closes reaches [`WindowTable::closed`] from
//!   `close_this_window`, the close every runner window goes through;
//! - a quit or a development restart fails an open still waiting, installing
//!   or mounting with [`OpenError::Quitting`], through
//!   `cancel_queued_windows`: the waiting and mounting ones in
//!   `cancel_waiting_opens`, which it runs first, and an installing one (its
//!   completion still queued) by failing that completion's open; a quit
//!   refuses a later open with it.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::Arc;

use flui_foundation::PresentationAddress;
use flui_foundation::panic::{FirstPanic, catch, payload_text};
use flui_runtime::frame_failure::{FrameFailureKind, FrameFailureReport};
use flui_view::__runtime::{OpenTicket, WindowHost, WindowTable};
use flui_view::{BoxedView, NewWindow, OpenError, WindowHandle, Windows};

use super::host::APP_RUNTIME;
use super::secondary_window::WindowReservation;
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
    /// the application's `config` and is woken through `proxy`.
    pub(super) fn new(config: &AppConfig, proxy: flui_native::PlatformProxy) -> Self {
        let host = Rc::new(RunnerWindowHost {
            config: config.clone(),
            proxy,
            opens: RefCell::default(),
            waiting: RefCell::default(),
            mounting: RefCell::default(),
        });
        let table = Rc::new(WindowTable::new(Rc::clone(&host) as Rc<dyn WindowHost>));
        Self { table, host }
    }

    /// Fail every open of this table still waiting, as [`cancel_waiting_opens`]
    /// does for the loop on this thread: for a loop that is letting its table go.
    pub(super) fn cancel_waiting_opens(&self) {
        self.host.cancel_waiting_opens();
    }
}

/// The capability over the loop's table, while a desktop loop runs on this
/// thread and its state is not borrowed.
pub(super) fn loop_windows() -> Option<Windows> {
    loop_table().map(|table| table.windows())
}

/// The loop's table, while a desktop loop runs on this thread.
fn loop_table() -> Option<Rc<WindowTable>> {
    APP_RUNTIME.with(|slot| {
        slot.try_borrow().ok().and_then(|runtime| {
            runtime
                .desktop_loop
                .as_ref()
                .map(|desktop| Rc::clone(&desktop.windows.table))
        })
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

/// Tell the loop's table that the window at `address` closed; a window that
/// closes while its root mounts answers its open first.
pub(super) fn window_closed(address: PresentationAddress) {
    if let Some(table) = loop_table() {
        table.closed(address);
    }
    let Some(host) = loop_host() else {
        return;
    };
    let ended = {
        let mut mounting = host.mounting.borrow_mut();
        mounting
            .iter()
            .position(|mounting| mounting.address == address)
            .map(|index| mounting.remove(index))
    };
    if let Some(mounting) = ended {
        mounting.answer(false);
    }
}

/// Answer every open whose window's first frame ran, then start the native
/// open of every open waiting for an owner turn. Called from a healthy owner
/// turn with no UI runtime checked out; a panic of one open is kept and
/// resumed after the rest were served.
pub(super) fn serve_opens() {
    let Some(host) = loop_host() else {
        return;
    };
    let framed = {
        let mut mounting = host.mounting.borrow_mut();
        let (framed, rest): (Vec<Mounting>, Vec<Mounting>) = std::mem::take(&mut *mounting)
            .into_iter()
            .partition(|mounting| mounting.open.first_mount.framed.get());
        *mounting = rest;
        framed
    };
    let mut first = FirstPanic::new();
    for mounting in framed {
        // The table's answer runs the record's wakers and the host's close;
        // contained, the first failure kept.
        first.contain(|| mounting.answer(true));
    }
    let waiting = std::mem::take(&mut *host.waiting.borrow_mut());
    for open in waiting {
        // One open's start runs contained; the first failure is kept.
        first.contain(|| open.start());
        first.retire(open);
    }
    first.resume();
}

/// The addresses of the installed windows whose opens wait for their first
/// frame, for a test to reach their UI runtimes.
#[cfg(all(test, feature = "testing"))]
pub(super) fn mounting_addresses() -> Vec<PresentationAddress> {
    loop_host().map_or_else(Vec::new, |host| {
        host.mounting
            .borrow()
            .iter()
            .map(|mounting| mounting.address)
            .collect()
    })
}

/// Have the opens waiting for an owner turn remember their placement under
/// `name`, which no window opened through [`Windows`] does
/// ([`opened_window_config`]), for a test of an open its placement read holds.
#[cfg(all(test, feature = "testing"))]
pub(super) fn waiting_opens_remember(name: &flui_platform::StorageName) {
    let host = loop_host().expect("a desktop loop runs on this thread");
    for open in host.waiting.borrow().iter() {
        let mut config = open.config.borrow_mut();
        let config = config.as_mut().expect("a waiting open keeps its config");
        config.placement = Some(*name);
    }
}

/// Whether an open waits for an owner turn: to start, or to be answered
/// after its window's first frame.
pub(super) fn opens_waiting() -> bool {
    loop_host().is_some_and(|host| {
        !host.waiting.borrow().is_empty()
            || host
                .mounting
                .borrow()
                .iter()
                .any(|mounting| mounting.open.first_mount.framed.get())
    })
}

/// Ask for an owner turn when an open waits for one: the drain that would
/// have served it returned early.
pub(super) fn ask_turn_if_opens_wait() {
    if opens_waiting() {
        super::host::ask_owner_turn();
    }
}

/// Fail every open still waiting for an owner turn or for its window's first
/// frame with [`OpenError::Quitting`]: the loop quits, or a development
/// restart retires the application that asked for them. A mounting window is
/// closed by the quit or the restart, as every window of the application.
pub(super) fn cancel_waiting_opens() {
    if let Some(host) = loop_host() {
        host.cancel_waiting_opens();
    }
}

impl RunnerWindowHost {
    fn cancel_waiting_opens(&self) {
        let waiting = std::mem::take(&mut *self.waiting.borrow_mut());
        let mounting = std::mem::take(&mut *self.mounting.borrow_mut());
        let mut first = FirstPanic::new();
        for open in waiting {
            // The table's answer runs the wakers of the open's record; contained,
            // the first failure kept.
            first.contain(|| open.fail(OpenError::Quitting));
            // The root's destructor is user code; contained, the first failure
            // kept.
            first.contain(|| drop(open.root.borrow_mut().take()));
            first.retire(open);
        }
        for Mounting { open, handle, .. } in mounting {
            first.retire(handle);
            first.contain(|| open.fail(OpenError::Quitting));
            first.retire(open);
        }
        first.resume();
    }
}

/// Close the window at `address` without asking, as a guard that let the
/// close through does.
fn close_without_asking(address: PresentationAddress) {
    let queues = APP_RUNTIME.with(|slot| {
        slot.try_borrow()
            .ok()
            .map(|runtime| Rc::clone(&runtime.window_commands))
    });
    if let Some(queues) = queues {
        queues.close_due(address);
    }
}

/// The runner's [`WindowHost`].
struct RunnerWindowHost {
    /// The configuration the loop started with, which every window opened
    /// through the table takes its runtime settings from. Kept here rather
    /// than read from the main controller, which is leased out while the main
    /// window mounts and gone once a resident application closes it.
    config: AppConfig,
    /// The loop's proxy, which a released reservation asks the exit policy
    /// through.
    proxy: flui_native::PlatformProxy,
    /// The opens whose installation has not begun, for
    /// [`cancel`](WindowHost::cancel) to find.
    opens: RefCell<Vec<Weak<TableOpen>>>,
    /// The opens admitted since the last owner turn, whose native open that
    /// turn starts.
    waiting: RefCell<Vec<Rc<TableOpen>>>,
    /// The installed windows whose open is answered at the owner turn after
    /// their first frame.
    mounting: RefCell<Vec<Mounting>>,
}

impl WindowHost for RunnerWindowHost {
    fn open(
        &self,
        ticket: OpenTicket,
        window: NewWindow,
        root: BoxedView,
    ) -> Result<(), OpenError> {
        // A refusal keeps no record in the table, and `root` drops on return.
        let (table, loop_identity, reservations) = APP_RUNTIME.with(|slot| {
            let runtime = slot.try_borrow().map_err(|_| OpenError::LoopGone)?;
            // The capability still reaches this table while the loop that held
            // it lets it go, which a quit does: its opens fail as this one.
            let desktop = runtime.desktop_loop.as_ref().ok_or(OpenError::Quitting)?;
            if runtime.quit_notification != crate::app::runtime::QuitNotification::Active {
                return Err(OpenError::Quitting);
            }
            Ok((
                Rc::downgrade(&desktop.windows.table),
                Arc::clone(&runtime.loop_identity),
                Arc::clone(&runtime.pending_window_reservations),
            ))
        })?;
        // Held from admission, so the loop waits for this window while the
        // open waits for its owner turn.
        let reservation = WindowReservation::hold(reservations, self.proxy.clone());
        let open = Rc::new(TableOpen {
            table,
            ticket,
            root: Rc::new(RefCell::new(Some(root))),
            config: RefCell::new(Some(opened_window_config(self.config.clone(), window))),
            reservation: RefCell::new(Some(reservation)),
            loop_identity,
            first_mount: Rc::default(),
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
        // nothing answers the table, which forgets the open. The loop stops
        // waiting for its window.
        open.answered.set(true);
        let reservation = open.reservation.borrow_mut().take();
        drop(reservation);
        Some(root)
    }

    fn ask_close(&self, address: PresentationAddress) {
        if let Some(handle) = super::window_handle(address) {
            // A window that closed already has nothing left to ask.
            let _closed = handle.request_close();
        }
    }

    fn close_now(&self, address: PresentationAddress) {
        close_without_asking(address);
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

/// What a window opened through [`Windows`] showed by its first frame:
/// whether a frame of its root ran, and the text of the first panic its tree
/// recovered from until then or of a render object's paint in that frame,
/// which fails its open (ADR-0446, ADR-0478 §5), as the
/// headless host's first pump does.
#[derive(Default)]
pub(super) struct FirstMount {
    framed: Cell<bool>,
    panicked: RefCell<Option<String>>,
}

impl FirstMount {
    /// Keep the text of a panic `report` says the window's tree recovered
    /// from, or that a render object's paint raised, before its first frame
    /// ended.
    pub(super) fn witness(&self, report: &FrameFailureReport) {
        if self.framed.get() {
            return;
        }
        // A paint panic of the first frame fails the open as a panic while mounting does: the
        // opener asked for content that did not mount whole (ADR-0478 §5).
        let (FrameFailureKind::RecoveredPanic { message, .. }
        | FrameFailureKind::PaintPanic { message, .. }) = &report.kind
        else {
            return;
        };
        let mut panicked = self.panicked.borrow_mut();
        if panicked.is_none() {
            *panicked = Some(message.to_string());
        }
    }

    /// The window's first frame that shows content ran (its widget frame
    /// through the pump, or a scene plugin's in its place): the next owner
    /// turn answers its open, and a later report is not the first mount's.
    pub(super) fn frame_ran(&self) {
        if !self.framed.replace(true) {
            super::host::ask_owner_turn();
        }
    }

    /// Whether the frame that answers the open ran, for a test of the wake
    /// that runs it.
    #[cfg(all(test, feature = "testing"))]
    pub(super) fn has_frame(&self) -> bool {
        self.framed.get()
    }
}

/// An installed window opened through [`Windows`], whose open is answered
/// once its first frame ran or it closed.
struct Mounting {
    open: Rc<TableOpen>,
    address: PresentationAddress,
    handle: WindowHandle,
}

impl Mounting {
    /// Answer the open: failed with [`OpenError::Panicked`] when the window's
    /// tree recovered from a panic while its root mounted, and the window
    /// closed when it is still `open`; installed otherwise, and closed at
    /// once when it is not `open`.
    fn answer(self, open: bool) {
        let Self {
            open: table_open,
            address,
            handle,
        } = self;
        table_open.answered.set(true);
        let Some(table) = table_open.table.upgrade() else {
            return;
        };
        let panicked = table_open.first_mount.panicked.borrow_mut().take();
        if let Some(text) = panicked {
            drop(handle);
            if open {
                close_without_asking(address);
            }
            table.failed(table_open.ticket, OpenError::Panicked(text));
        } else {
            table.installed(table_open.ticket, address, handle);
            if !open {
                table.closed(address);
            }
        }
    }
}

/// One open through [`Windows`], from its admission until its table hears how
/// it ended.
pub(super) struct TableOpen {
    table: Weak<WindowTable>,
    ticket: OpenTicket,
    root: RootSlot<BoxedView>,
    /// The window's configuration, until its native open starts.
    config: RefCell<Option<AppConfig>>,
    /// The window the loop waits for, from the admission until the native
    /// open takes it or a cancel releases it.
    reservation: RefCell<Option<WindowReservation>>,
    /// The loop the open was admitted on.
    loop_identity: Arc<()>,
    /// What the window's first frame showed.
    first_mount: Rc<FirstMount>,
    /// Whether the table was answered, or never will be (a cancel).
    answered: Cell<bool>,
}

impl TableOpen {
    /// Start the native open of a waiting open, whose installation answers
    /// the table on a later owner turn; one cancelled while it waited is not
    /// started. A panic before the installation was queued fails the open
    /// with its text, then resumes.
    fn start(self: &Rc<Self>) {
        if self.answered.get() {
            return;
        }
        let Some(config) = self.config.borrow_mut().take() else {
            return;
        };
        // Taken only here or by a cancel, which answered the open first.
        let Some(reservation) = self.reservation.borrow_mut().take() else {
            return;
        };
        let started = catch(|| {
            super::secondary_window::open_table_window(
                config,
                Rc::clone(&self.root),
                reservation,
                Rc::clone(self),
            )
        });
        match started {
            Ok(Ok(())) => {}
            Ok(Err(error)) => Self::answer(self, Err(error)),
            Err(caught) => {
                let text = payload_text(caught.payload())
                    .unwrap_or("a panic with no text")
                    .to_owned();
                let mut first = FirstPanic::from(caught);
                first.contain(|| self.fail(OpenError::Panicked(text)));
                first.resume();
            }
        }
    }

    /// What the window's first frame shows, for its installation to watch.
    pub(super) fn first_mount(&self) -> Rc<FirstMount> {
        Rc::clone(&self.first_mount)
    }

    /// Answer the table with how the installation ended: a window installed
    /// at the address waits for its first frame, a failure fails the open.
    /// Only the first answer counts; a window installed after it is handed to
    /// the table, which closes it, since no record keeps it.
    pub(super) fn answer(this: &Rc<Self>, result: Result<PresentationAddress, AppWindowError>) {
        let address = match result {
            Ok(address) => address,
            Err(error) => {
                let error = this.open_error(error);
                this.fail(error);
                return;
            }
        };
        let Some(table) = this.table.upgrade() else {
            this.answered.set(true);
            return;
        };
        let Some(handle) = super::window_handle(address) else {
            // Closed between its installation and this answer.
            this.fail(OpenError::Mount(Rc::new(
                OpenCancelled::ClosedWhileInstalled,
            )));
            return;
        };
        if this.answered.get() {
            table.installed(this.ticket, address, handle);
            return;
        }
        let mounting = Mounting {
            open: Rc::clone(this),
            address,
            handle,
        };
        match loop_host() {
            Some(host) if !this.first_mount.framed.get() => {
                host.mounting.borrow_mut().push(mounting);
            }
            _ => mounting.answer(true),
        }
    }

    /// Fail the open with `error`, unless it was answered.
    pub(super) fn fail(&self, error: OpenError) {
        if self.answered.replace(true) {
            return;
        }
        if let Some(table) = self.table.upgrade() {
            table.failed(self.ticket, error);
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
            AppWindowError::Cancelled => self.stopped(),
        }
    }

    /// Why an open the runner cancelled or refused stopped: the application
    /// quits, or the loop it was admitted on is gone or replaced, or its
    /// window closed before its root was installed. A quit's or a restart's
    /// own cancel answers [`OpenError::Quitting`] through [`Self::fail`].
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

#[cfg(test)]
impl TableOpen {
    /// The record of the open of `ticket` in `table`, admitted on the loop
    /// this thread runs, for a test that queues the window's installation by
    /// hand; its outcome is answered to `table` as the runner answers it.
    pub(super) fn for_test(table: &Rc<WindowTable>, ticket: OpenTicket) -> Rc<Self> {
        Rc::new(Self {
            table: Rc::downgrade(table),
            ticket,
            root: Rc::default(),
            config: RefCell::new(None),
            reservation: RefCell::new(None),
            loop_identity: APP_RUNTIME.with(|slot| Arc::clone(&slot.borrow().loop_identity)),
            first_mount: Rc::default(),
            answered: Cell::new(false),
        })
    }
}

impl Drop for TableOpen {
    /// An open the runner dropped without answering (a waiting open its loop
    /// discarded) fails, so its record does not stay `Opening`.
    fn drop(&mut self) {
        if !self.answered.get() {
            let error = self.open_error(AppWindowError::Cancelled);
            self.fail(error);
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
