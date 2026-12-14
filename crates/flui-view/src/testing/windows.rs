//! A window host whose answers a test scripts, for the rules of the
//! [`WindowTable`](crate::WindowTable) (ADR-0446).
//!
//! [`ScriptedWindowHost`] creates no native window: it records every call the
//! table makes, refuses an open or a cancel as the test says, and runs the
//! test's code from inside [`WindowHost::ask_close`], where a host may answer
//! synchronously. The test answers each open itself, through the table's
//! `installed` and `failed`, with a handle from [`window_source`].

use std::cell::{Cell, RefCell};

use flui_foundation::PresentationAddress;
use flui_foundation::geometry::Size;
use flui_platform::{SubmitError, WindowCommand, WindowControl, WindowExtent, WindowGeometry};

use crate::view::BoxedView;
use crate::window_handle::WindowSource;
use crate::windows::{NewWindow, OpenError, OpenTicket, WindowHost};

/// One call the table made of a [`ScriptedWindowHost`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum HostCall {
    /// [`WindowHost::open`], with the title of the window it describes.
    Open {
        /// The open's ticket.
        ticket: OpenTicket,
        /// The window's title.
        title: String,
    },
    /// [`WindowHost::cancel`].
    Cancel(OpenTicket),
    /// [`WindowHost::ask_close`].
    AskClose(PresentationAddress),
    /// [`WindowHost::close_now`].
    CloseNow(PresentationAddress),
}

type AskCloseHook = Box<dyn FnMut(PresentationAddress)>;

/// A [`WindowHost`] whose answers a test scripts; see the
/// [module documentation](self).
#[derive(Default)]
pub struct ScriptedWindowHost {
    calls: RefCell<Vec<HostCall>>,
    /// What the next open is refused with at admission.
    refusal: RefCell<Option<OpenError>>,
    /// What `cancel` answers: `false` until the test says otherwise.
    cancels: Cell<bool>,
    on_ask_close: RefCell<Option<AskCloseHook>>,
}

impl std::fmt::Debug for ScriptedWindowHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScriptedWindowHost")
            .field("calls", &self.calls.borrow())
            .field("cancels", &self.cancels.get())
            .finish_non_exhaustive()
    }
}

impl ScriptedWindowHost {
    /// A host that admits every open and cancels none.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Refuse the next open at admission with `error`.
    pub fn refuse_next(&self, error: OpenError) {
        *self.refusal.borrow_mut() = Some(error);
    }

    /// Answer every later [`WindowHost::cancel`] with `cancels`.
    pub fn answer_cancel(&self, cancels: bool) {
        self.cancels.set(cancels);
    }

    /// Run `hook` from inside every later [`WindowHost::ask_close`], after
    /// the call is recorded.
    pub fn on_ask_close(&self, hook: impl FnMut(PresentationAddress) + 'static) {
        *self.on_ask_close.borrow_mut() = Some(Box::new(hook));
    }

    /// Every call the table made, in order.
    #[must_use]
    pub fn calls(&self) -> Vec<HostCall> {
        self.calls.borrow().clone()
    }

    /// The ticket of the last open the host admitted.
    ///
    /// # Panics
    ///
    /// When the host admitted no open.
    #[must_use]
    pub fn last_ticket(&self) -> OpenTicket {
        self.calls
            .borrow()
            .iter()
            .rev()
            .find_map(|call| match call {
                HostCall::Open { ticket, .. } => Some(*ticket),
                _ => None,
            })
            .expect("the host admitted an open")
    }

    fn record(&self, call: HostCall) {
        self.calls.borrow_mut().push(call);
    }
}

impl WindowHost for ScriptedWindowHost {
    fn open(
        &self,
        ticket: OpenTicket,
        window: NewWindow,
        root: BoxedView,
    ) -> Result<(), OpenError> {
        drop(root);
        let refusal = self.refusal.borrow_mut().take();
        if let Some(error) = refusal {
            return Err(error);
        }
        self.record(HostCall::Open {
            ticket,
            title: window.title,
        });
        Ok(())
    }

    fn cancel(&self, ticket: OpenTicket) -> bool {
        self.record(HostCall::Cancel(ticket));
        self.cancels.get()
    }

    fn ask_close(&self, address: PresentationAddress) {
        self.record(HostCall::AskClose(address));
        let hook = self.on_ask_close.borrow_mut().take();
        if let Some(mut hook) = hook {
            hook(address);
            let mut slot = self.on_ask_close.borrow_mut();
            if slot.is_none() {
                *slot = Some(hook);
            }
        }
    }

    fn close_now(&self, address: PresentationAddress) {
        self.record(HostCall::CloseNow(address));
    }
}

/// A control over a window that does not exist: a fixed state, every
/// command accepted and dropped.
struct InertControl;

impl WindowControl for InertControl {
    fn state(&self) -> flui_platform::WindowState {
        let size = Size::new(320.0, 240.0);
        flui_platform::WindowState::new(
            WindowGeometry::try_new(None, size).expect("a finite size"),
            WindowExtent::try_new(size).expect("a finite size"),
        )
    }

    fn submit(&self, _command: WindowCommand) -> Result<(), SubmitError> {
        Ok(())
    }

    fn request_close(&self) {}
}

/// A window source over a window that does not exist, whose
/// [`handle`](WindowSource::handle) a test hands to
/// [`WindowTable::installed`](crate::WindowTable::installed). Keep it while
/// the handle should answer open.
#[must_use]
pub fn window_source() -> WindowSource {
    WindowSource::new(InertControl)
}
