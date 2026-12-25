//! The windows a [`HeadlessHost`] opens for the window table its widgets reach
//! through `LifecycleContext::windows` (ADR-0446).
//!
//! The table's rules (the state, a drop, the bound, the hand-off to the loop)
//! are `flui-view`'s [`WindowTable`]; this file only maps the table's calls
//! onto the host's own windows, as a runner maps them onto native ones. The
//! table asks from inside a widget's lifecycle hook, while the host's UI
//! runtime builds, so every request waits for the host's next turn, as a
//! runner's waits for its next owner turn:
//!
//! - an open is installed at the turn beside the open windows, in the same UI
//!   runtime (the host has one), with the primary window's platform and close
//!   handler, its root attached as [`attach_to`](HeadlessHost::attach_to)
//!   attaches one, and is answered with
//!   [`installed`](WindowTable::installed) or [`failed`](WindowTable::failed);
//!   until then [`WindowHost::cancel`] hands its root back;
//! - an ask, the close a dropped `OpenWindow` asks of its window, is put to
//!   the window's guard and close handler for
//!   [`CloseReason::Owner`](flui_view::CloseReason::Owner);
//! - a close without asking closes the window past every hold;
//! - every window that closes is reported with
//!   [`closed`](WindowTable::closed);
//! - a quit fails an open still pending with [`OpenError::Quitting`] and
//!   refuses every later one, and a retired host refuses with
//!   [`OpenError::LoopGone`].

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use flui_foundation::panic::{FirstPanic, catch};
use flui_foundation::{PresentationAddress, PresentationId, UiRuntimeId};
use flui_runtime::frame_failure::{FrameFailureKind, FrameFailureReport};
use flui_runtime::owner_turn::CloseRequestHandler;
use flui_view::__runtime::{OpenTicket, WindowHost, WindowTable};
use flui_view::BoxedView;
use flui_view::{NewWindow, OpenError, WindowHandle, Windows};

use super::window::HeadlessWindow;
use super::{CloseAsks, HeadlessHost, HeadlessWindowId};

/// The host's window table, the requests it made of the host and the windows
/// whose roots mount in the next frame.
pub(super) struct HostWindows {
    table: Rc<WindowTable>,
    requests: Rc<WindowRequests>,
    mounts: Rc<MountWatch>,
}

impl HostWindows {
    /// The table of a host whose UI runtime is `ui_runtime_id`: an ask goes to
    /// `close_asks`, as a widget's own close does, and an opened window is
    /// answered by `close_handler`, as the primary window is.
    pub(super) fn new(
        ui_runtime_id: UiRuntimeId,
        close_asks: CloseAsks,
        close_handler: Option<CloseRequestHandler>,
    ) -> Self {
        let requests = Rc::new(WindowRequests {
            ui_runtime_id,
            close_asks,
            close_handler,
            opens: RefCell::default(),
            closes_now: RefCell::default(),
            refusal: Cell::new(None),
        });
        Self {
            table: Rc::new(WindowTable::new(Rc::clone(&requests) as Rc<dyn WindowHost>)),
            requests,
            mounts: Rc::default(),
        }
    }

    /// The capability every window's widgets reach.
    pub(super) fn windows(&self) -> Windows {
        self.table.windows()
    }

    /// What the UI runtime's frame-failure handler tells of the mounting
    /// roots.
    pub(super) fn mount_watch(&self) -> Rc<MountWatch> {
        Rc::clone(&self.mounts)
    }
}

/// Why the host refuses a new open.
#[derive(Clone, Copy)]
enum Refusal {
    /// The application quit.
    Quitting,
    /// The host's last window closed and retired its UI runtime.
    LoopGone,
}

impl Refusal {
    fn error(self) -> OpenError {
        match self {
            Self::Quitting => OpenError::Quitting,
            Self::LoopGone => OpenError::LoopGone,
        }
    }
}

/// A window whose root the host attached, waiting for its first frame.
struct Mounting {
    ticket: OpenTicket,
    id: PresentationId,
    handle: WindowHandle,
}

/// The windows whose roots mount in the next frame, and the text of each
/// panic their trees recovered from, or their render objects' paint raised,
/// meanwhile.
#[derive(Default)]
pub(super) struct MountWatch {
    mounting: RefCell<Vec<Mounting>>,
    recovered: RefCell<Vec<(PresentationId, String)>>,
}

impl MountWatch {
    /// Keep the text of a panic `report` says a tree recovered from, or a
    /// render object's paint raised (ADR-0478 §5), when
    /// it names a window whose root is mounting: such a root fails its open.
    pub(super) fn witness(&self, report: &FrameFailureReport) {
        // A paint panic of the first frame fails the open as a panic while mounting does: the
        // opener asked for content that did not mount whole (ADR-0478 §5).
        let (FrameFailureKind::RecoveredPanic { message, .. }
        | FrameFailureKind::PaintPanic { message, .. }) = &report.kind
        else {
            return;
        };
        let presentation = report.address.presentation_id;
        if self
            .mounting
            .borrow()
            .iter()
            .any(|mounting| mounting.id == presentation)
        {
            self.recovered
                .borrow_mut()
                .push((presentation, message.to_string()));
        }
    }
}

/// An admitted open the host's next turn installs.
struct PendingOpen {
    ticket: OpenTicket,
    window: NewWindow,
    root: BoxedView,
}

/// The host side of the table: what it asked, kept for the host's next turn.
struct WindowRequests {
    ui_runtime_id: UiRuntimeId,
    close_asks: CloseAsks,
    close_handler: Option<CloseRequestHandler>,
    opens: RefCell<VecDeque<PendingOpen>>,
    closes_now: RefCell<Vec<PresentationId>>,
    refusal: Cell<Option<Refusal>>,
}

impl WindowRequests {
    /// The presentation of this host at `address`, or `None` for another
    /// host's window.
    fn presentation(&self, address: PresentationAddress) -> Option<PresentationId> {
        (address.ui_runtime_id == self.ui_runtime_id).then_some(address.presentation_id)
    }
}

impl WindowHost for WindowRequests {
    fn open(
        &self,
        ticket: OpenTicket,
        window: NewWindow,
        root: BoxedView,
    ) -> Result<(), OpenError> {
        if let Some(refusal) = self.refusal.get() {
            return Err(refusal.error());
        }
        self.opens.borrow_mut().push_back(PendingOpen {
            ticket,
            window,
            root,
        });
        Ok(())
    }

    fn cancel(&self, ticket: OpenTicket) -> Option<BoxedView> {
        let mut opens = self.opens.borrow_mut();
        let position = opens.iter().position(|open| open.ticket == ticket)?;
        opens.remove(position).map(|open| open.root)
    }

    fn ask_close(&self, address: PresentationAddress) {
        if let Some(presentation) = self.presentation(address) {
            self.close_asks
                .borrow_mut()
                .push((presentation, flui_platform::CloseAsker::Owner));
        }
    }

    fn close_now(&self, address: PresentationAddress) {
        if let Some(presentation) = self.presentation(address) {
            self.closes_now.borrow_mut().push(presentation);
        }
    }
}

impl HeadlessHost {
    /// The window presented at `address`, while it is open: how a test finds
    /// a window its widgets opened through `Windows`
    /// ([`OpenWindow::address`](flui_view::OpenWindow::address)).
    #[must_use]
    pub fn window_at(&self, address: PresentationAddress) -> Option<HeadlessWindowId> {
        (address.ui_runtime_id == self.ui_runtime_id)
            .then_some(HeadlessWindowId(address.presentation_id))
            .filter(|window| self.is_open(*window))
    }

    /// The capability the widgets of every window of this host reach.
    pub(super) fn windows(&self) -> Windows {
        self.windows.windows()
    }

    /// Tell the table that the window at `address` closed.
    pub(super) fn window_closed(&self, address: PresentationAddress) {
        let table = Rc::clone(&self.windows.table);
        table.closed(address);
    }

    /// The application quits: an open still pending, or whose window's root
    /// no frame has mounted yet, fails with [`OpenError::Quitting`] and its
    /// window closes, as a runner's quit cancels an open still installing;
    /// every later open is refused with it. A panic goes to `first`.
    pub(super) fn quit_windows(&mut self, first: &mut FirstPanic) {
        let mounts = Rc::clone(&self.windows.mounts);
        let mounting = std::mem::take(&mut *mounts.mounting.borrow_mut());
        mounts.recovered.borrow_mut().clear();
        let table = Rc::clone(&self.windows.table);
        for Mounting { ticket, id, handle } in mounting {
            first.retire(handle);
            first.contain(|| self.close_opened(id));
            first.contain(|| table.failed(ticket, OpenError::Quitting));
        }
        self.refuse_opens(Refusal::Quitting, first);
    }

    /// Refuse every later open for `refusal`, and fail each open still
    /// pending with it; its root is dropped once the table answered.
    fn refuse_opens(&self, refusal: Refusal, first: &mut FirstPanic) {
        let requests = &self.windows.requests;
        if requests.refusal.get().is_none() {
            requests.refusal.set(Some(refusal));
        }
        let pending = std::mem::take(&mut *requests.opens.borrow_mut());
        let table = Rc::clone(&self.windows.table);
        for open in pending {
            first.contain(|| table.failed(open.ticket, refusal.error()));
            first.retire(open);
        }
    }

    /// Carry out what the table asked since the last turn: answer the
    /// windows whose roots an earlier turn attached and no frame has built
    /// since, close the windows the table closes without asking, then
    /// install the opens queued before this call, in order. A panic goes to
    /// `first`.
    pub(super) fn serve_window_requests(&mut self, first: &mut FirstPanic) {
        self.answer_mounted(first);
        let closes = std::mem::take(&mut *self.windows.requests.closes_now.borrow_mut());
        for id in closes {
            if self.is_open(HeadlessWindowId(id)) {
                first.contain(|| {
                    self.ui_runtime().commit_composition_for_close(id);
                    self.close_presentation(id);
                });
            }
        }
        if self.is_retired() {
            self.refuse_opens(Refusal::LoopGone, first);
            return;
        }
        // An open a root installed here asks for is the next turn's.
        let due = self.windows.requests.opens.borrow().len();
        for _ in 0..due {
            let open = self.windows.requests.opens.borrow_mut().pop_front();
            let Some(open) = open else {
                break;
            };
            self.install_opened(open, first);
        }
    }

    /// Install `open` beside the open windows and attach its root, whose
    /// first frame [`answer_mounted`](Self::answer_mounted) answers. A window
    /// whose installation panicked or whose root did not attach is closed and
    /// its open fails; the panic goes to `first`.
    fn install_opened(&mut self, open: PendingOpen, first: &mut FirstPanic) {
        let PendingOpen {
            ticket,
            window,
            root,
        } = open;
        let table = Rc::clone(&self.windows.table);
        if self.is_retired() {
            first.contain(|| table.failed(ticket, OpenError::LoopGone));
            first.retire(root);
            return;
        }
        let mut headless = HeadlessWindow::new(1, 1);
        headless.size.set(window.size);
        headless.platform = self.primary.window.platform;
        headless.in_browser = self.primary.window.in_browser;
        headless.assets.clone_from(&self.primary.window.assets);
        headless
            .close_request_handler
            .clone_from(&self.windows.requests.close_handler);
        let mut installing = FirstPanic::new();
        let (id, handle) = self.install_window_into(headless, &mut installing);
        let attached = if installing.is_held() {
            None
        } else {
            match catch(|| {
                self.ui_runtime()
                    .attach_root_widget_to(id, &flui_widgets::app_root(root))
            }) {
                Ok(attached) => Some(attached),
                Err(caught) => {
                    installing.absorb(FirstPanic::from(caught));
                    None
                }
            }
        };
        let error = match attached {
            Some(Ok(())) => {
                self.windows
                    .mounts
                    .mounting
                    .borrow_mut()
                    .push(Mounting { ticket, id, handle });
                return;
            }
            Some(Err(refused)) => OpenError::Mount(Rc::new(refused)),
            None => OpenError::Panicked(
                installing
                    .held()
                    .and_then(flui_foundation::panic::payload_text)
                    .unwrap_or("a panic with no text")
                    .to_owned(),
            ),
        };
        // No record keeps the window: it closes before the table hears of the
        // failure, so the table never learns its address.
        first.contain(|| self.close_opened(id));
        first.contain(|| table.failed(ticket, error));
        first.absorb(installing);
    }

    /// Answer every window whose root was attached: one whose tree recovered
    /// from a panic while its root mounted is closed and fails with that
    /// panic's text, one that closed meanwhile opened and closed, and every
    /// other is open. A panic goes to `first`.
    ///
    /// A pump attaches roots in its settle and answers them after its frame,
    /// and between the two no host path closes a window: the closed branch
    /// keeps a record from staying `Opening` should one come to, and no test
    /// reaches it.
    pub(super) fn answer_mounted(&mut self, first: &mut FirstPanic) {
        let mounts = Rc::clone(&self.windows.mounts);
        let mounting = std::mem::take(&mut *mounts.mounting.borrow_mut());
        let recovered = std::mem::take(&mut *mounts.recovered.borrow_mut());
        if mounting.is_empty() {
            return;
        }
        let table = Rc::clone(&self.windows.table);
        for Mounting { ticket, id, handle } in mounting {
            let address = self.address(id);
            let panicked = recovered
                .iter()
                .find(|(presentation, _)| *presentation == id)
                .map(|(_, text)| text.clone());
            if let Some(text) = panicked {
                first.retire(handle);
                first.contain(|| self.close_opened(id));
                first.contain(|| table.failed(ticket, OpenError::Panicked(text)));
                continue;
            }
            let open = self.is_open(HeadlessWindowId(id));
            first.contain(|| table.installed(ticket, address, handle));
            if !open {
                first.contain(|| table.closed(address));
            }
        }
    }

    /// Close window `id`, which no record of the table keeps, past every hold.
    fn close_opened(&mut self, id: PresentationId) {
        if self.is_open(HeadlessWindowId(id)) {
            self.ui_runtime().commit_composition_for_close(id);
            self.close_presentation(id);
        }
    }
}
