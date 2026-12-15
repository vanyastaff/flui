//! A window host whose answers a test scripts, for the rules of the
//! [`WindowTable`](crate::__runtime::WindowTable) (ADR-0446).
//!
//! [`ScriptedWindowHost`] creates no native window: it records every call the
//! table makes, keeps each admitted root until a cancel hands it back,
//! refuses an open or a cancel as the test says, panics where the test says,
//! and runs the test's code from inside [`WindowHost::open`] and
//! [`WindowHost::ask_close`], where a host may answer synchronously. The test
//! answers each open itself, through the table's `installed` and `failed`,
//! with a handle from [`window_source`].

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
    /// [`WindowHost::open`], with the title of the window it describes,
    /// whether the host then admitted it or not.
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

type OpenHook = Box<dyn FnMut(OpenTicket)>;
type AskCloseHook = Box<dyn FnMut(PresentationAddress)>;

/// The panic a [`ScriptedWindowHost`] raises where the test scripts one.
pub const SCRIPTED_PANIC: &str = "the scripted window host panicked";

/// A [`WindowHost`] whose answers a test scripts; see the
/// [module documentation](self).
#[derive(Default)]
pub struct ScriptedWindowHost {
    calls: RefCell<Vec<HostCall>>,
    /// The roots of the admitted opens no cancel handed back yet.
    roots: RefCell<Vec<(OpenTicket, BoxedView)>>,
    /// What the next open is refused with at admission.
    refusal: RefCell<Option<OpenError>>,
    /// Whether the next open panics, after its hook ran.
    panics_in_open: Cell<bool>,
    /// Whether `cancel` hands back the root: `false` until the test says
    /// otherwise.
    cancels: Cell<bool>,
    /// Whether the next cancel panics.
    panics_in_cancel: Cell<bool>,
    on_open: RefCell<Option<OpenHook>>,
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

    /// Panic with [`SCRIPTED_PANIC`] in the next [`WindowHost::open`],
    /// after its hook ran.
    pub fn panic_in_next_open(&self) {
        self.panics_in_open.set(true);
    }

    /// Whether every later [`WindowHost::cancel`] hands back the open's root
    /// (`true`) or lets the open continue (`false`).
    pub fn answer_cancel(&self, cancels: bool) {
        self.cancels.set(cancels);
    }

    /// Panic with [`SCRIPTED_PANIC`] in the next [`WindowHost::cancel`],
    /// after the call is recorded.
    pub fn panic_in_next_cancel(&self) {
        self.panics_in_cancel.set(true);
    }

    /// Run `hook` with the open's ticket from inside every later
    /// [`WindowHost::open`], after the call is recorded and before the host
    /// refuses or panics as scripted.
    pub fn on_open(&self, hook: impl FnMut(OpenTicket) + 'static) {
        *self.on_open.borrow_mut() = Some(Box::new(hook));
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

    /// The ticket of the last open the table asked the host for.
    ///
    /// # Panics
    ///
    /// When the table asked for no open.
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
            .expect("the table asked the host for an open")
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
        self.record(HostCall::Open {
            ticket,
            title: window.title,
        });
        let hook = self.on_open.borrow_mut().take();
        if let Some(mut hook) = hook {
            hook(ticket);
            let mut slot = self.on_open.borrow_mut();
            if slot.is_none() {
                *slot = Some(hook);
            }
        }
        assert!(!self.panics_in_open.take(), "{SCRIPTED_PANIC}");
        let refusal = self.refusal.borrow_mut().take();
        if let Some(error) = refusal {
            return Err(error);
        }
        self.roots.borrow_mut().push((ticket, root));
        Ok(())
    }

    fn cancel(&self, ticket: OpenTicket) -> Option<BoxedView> {
        self.record(HostCall::Cancel(ticket));
        assert!(!self.panics_in_cancel.take(), "{SCRIPTED_PANIC}");
        if !self.cancels.get() {
            return None;
        }
        let mut roots = self.roots.borrow_mut();
        let index = roots.iter().position(|(kept, _)| *kept == ticket)?;
        Some(roots.remove(index).1)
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

    fn request_close(&self, _asker: flui_platform::CloseAsker) {}
}

/// A window source over a window that does not exist, whose
/// [`handle`](WindowSource::handle) a test hands to
/// [`WindowTable::installed`](crate::__runtime::WindowTable::installed). Keep
/// it while the handle should answer open.
#[must_use]
pub fn window_source() -> WindowSource {
    WindowSource::new(InertControl)
}
