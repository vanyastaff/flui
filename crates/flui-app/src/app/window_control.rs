//! The application's control over its window (ADR-0237): the commands app code
//! queues through a `WindowHandle`, and their application on the owner thread.
//!
//! A command is admitted when it is submitted ([`WindowCommand::admit`] against
//! the capabilities of the window's snapshot), queued as the
//! [`AdmittedCommand`] that admission built, and applied at the start of the
//! owner's next turn, before its frame, in submission order (ADR-0254 §2). A
//! command whose capabilities changed in between is admitted again then. It
//! is not applied inline:
//! a native call such as `SetWindowPos` re-enters the window procedure
//! synchronously, which would deliver a resize into the middle of the code that
//! asked for it. A command submitted while the queue is being applied runs on
//! the following turn.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::{Rc, Weak as RcWeak};

use flui_foundation::PresentationAddress;
use flui_foundation::panic::FirstPanic;
use flui_platform::PlatformWindow;
use flui_platform::{
    AdmissionError, AdmittedCommand, ApplyError, CloseAsker, CommandRefusal, SubmitError,
    WindowCommand, WindowControl, WindowState,
};
use flui_view::__runtime::WindowSource;
use flui_view::WindowHandle;

use flui_runtime::owner_turn::{CloseRequestError, CloseRequestRouter, CloseResponse};
use flui_view::CloseReason;

/// One unit of queued work for a window, applied in the order it was queued.
enum QueuedOperation {
    Command(AdmittedCommand),
    /// Ask the window to close through the application's close-request
    /// handler, which may veto.
    Close(CloseAsker),
    /// Carry out a close the window's close guard recorded and has now let
    /// through, without asking again.
    DueClose,
    /// Tell the window whether it holds unsaved work.
    UnsavedWork(bool),
}

/// A window's queued work and the way back to the window.
pub(crate) struct WindowQueue {
    window: std::rc::Weak<dyn PlatformWindow>,
    pending: RefCell<VecDeque<QueuedOperation>>,
    any_pending: Rc<Cell<bool>>,
    address: PresentationAddress,
    router: Rc<CloseRequestRouter>,
    /// Asks the owner for a turn; `false` when it cannot be woken.
    wake: Rc<dyn Fn() -> bool>,
}

impl WindowQueue {
    fn push_pending(&self, work: QueuedOperation) {
        self.pending.borrow_mut().push_back(work);
        self.any_pending.set(true);
    }

    /// Ask the owner for the turn that applies this queue.
    fn ask_for_turn(&self, window: &dyn PlatformWindow) {
        if !(self.wake)() {
            // No owner wake path: a redraw guarantees a turn on every backend.
            window.request_redraw();
        }
    }

    /// Ask for a turn again if work is still waiting: the turn that should have
    /// applied it did not.
    fn rearm(&self) {
        if self.pending.borrow().is_empty() {
            return;
        }
        if let Some(window) = self.window.upgrade() {
            self.ask_for_turn(&*window);
        }
    }

    /// Apply what was queued before this call, in order. What the applied work
    /// queues goes to the next turn. A failure of one command is reported and
    /// the rest of the queue still applies. A close that goes ahead ends the
    /// batch: what was queued after it is dropped with the window.
    fn apply_pending(&self) {
        let batch = std::mem::take(&mut *self.pending.borrow_mut());
        if batch.is_empty() {
            return;
        }
        // A window that is gone takes its commands with it: they are dropped,
        // not given back to a queue no turn can ever apply them from.
        let Some(window) = self.window.upgrade() else {
            return;
        };
        // From here the batch is owned by a guard that gives back whatever is
        // still unapplied if a command panics: the rest waits for the next
        // turn instead of being lost with the unwind.
        let mut batch = UnappliedBatch {
            queue: self,
            rest: batch,
        };
        while let Some(work) = batch.rest.pop_front() {
            match work {
                QueuedOperation::Command(admitted) => {
                    if let Err(refusal) = apply_admitted(&*window, admitted) {
                        report(&*window, &refusal);
                    }
                }
                QueuedOperation::Close(asker) => {
                    if self.close_with_veto(asker) {
                        batch.rest.clear();
                    }
                }
                QueuedOperation::UnsavedWork(held) => window.mark_unsaved_work(held),
                QueuedOperation::DueClose => {
                    if self.close_now() {
                        batch.rest.clear();
                    }
                }
            }
        }
    }

    /// Close the window unless its close guard or the application's
    /// close-request handler refuses a close for the reason `asker` names:
    /// [`CloseReason::User`] for a control the user pressed,
    /// [`CloseReason::Owner`] for code that holds the window's handle. A
    /// refusal is recorded as that close of the window, never as consent to
    /// a quit (ADR-0446).
    /// `true` when the window is closed or was already gone, which ends the
    /// batch. A close the window refused (its capabilities do not take one) or
    /// its window system failed leaves the window open, so the rest of the
    /// batch still applies to it.
    fn close_with_veto(&self, asker: CloseAsker) -> bool {
        if self.router.consult(self.address, CloseReason::from(asker)) != CloseResponse::Close {
            return false;
        }
        self.close_now()
    }

    /// Close the window now, past every veto. `true` as [`Self::close_with_veto`]
    /// answers it.
    fn close_now(&self) -> bool {
        match self.router.request_close(self.address) {
            Ok(())
            | Err(CloseRequestError::Failed {
                error: ApplyError::Closed,
                ..
            }) => true,
            Err(error @ (CloseRequestError::Refused { .. } | CloseRequestError::Failed { .. })) => {
                tracing::warn!(%error, "a queued window close was not carried out; the window stays");
                false
            }
            Err(error) => {
                tracing::debug!(%error, "a queued window close found the window already gone");
                true
            }
        }
    }
}

/// Apply `admitted` to `window`. A command the window answers
/// [`Superseded`](ApplyError::Superseded), as its capabilities changed after the
/// command was admitted, is admitted again against the window's snapshot now
/// (the queue is its caller) and applied in its place; one the window no
/// longer honours is refused then.
fn apply_admitted(
    window: &dyn PlatformWindow,
    admitted: AdmittedCommand,
) -> Result<(), CommandRefusal> {
    let command = admitted.command().clone();
    match window.apply(admitted) {
        Err(ApplyError::Superseded) => command.admit_and_apply(window),
        outcome => Ok(outcome?),
    }
}

/// Report a queued command the window did not carry out: a failure of the
/// window system as a warning; a refusal with its reason and whether asking
/// again could help, since a refusal for good is not worth retrying from the
/// application.
fn report(window: &dyn PlatformWindow, refusal: &CommandRefusal) {
    match refusal {
        CommandRefusal::Apply(ApplyError::Platform(failure)) => {
            tracing::warn!(
                window = ?window.id(),
                %failure,
                "the window system failed a window command"
            );
        }
        CommandRefusal::Admission(AdmissionError::Unsupported(absent)) => {
            tracing::debug!(
                window = ?window.id(),
                reason = ?absent.reason,
                retryable = absent.is_retryable(),
                "the window no longer takes a queued window command"
            );
        }
        other @ (CommandRefusal::Admission(_) | CommandRefusal::Apply(_)) => {
            tracing::debug!(
                window = ?window.id(),
                error = %other,
                "a queued window command was not applied"
            );
        }
    }
}

/// The part of a batch not yet applied. If the walk unwinds, dropping this puts
/// it back at the front of the queue, ahead of anything queued meanwhile, so the
/// next turn applies it in the order it was submitted.
struct UnappliedBatch<'a> {
    queue: &'a WindowQueue,
    rest: VecDeque<QueuedOperation>,
}

impl Drop for UnappliedBatch<'_> {
    fn drop(&mut self) {
        if self.rest.is_empty() {
            return;
        }
        let mut pending = self.queue.pending.borrow_mut();
        let newer = std::mem::replace(&mut *pending, std::mem::take(&mut self.rest));
        pending.extend(newer);
        self.queue.any_pending.set(true);
    }
}

/// Marks a walk over the queues as in progress, and unmarks it however the walk
/// ends.
struct Applying<'a>(&'a Cell<bool>);

impl Drop for Applying<'_> {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

/// Every window's queue, applied together at the start of an owner turn.
#[derive(Default)]
pub(crate) struct WindowCommandQueues {
    queues: RefCell<Vec<(RcWeak<WindowQueue>, WindowHandle)>>,
    any_pending: Rc<Cell<bool>>,
    applying: Cell<bool>,
}

impl WindowCommandQueues {
    fn register(&self, queue: &Rc<WindowQueue>, handle: WindowHandle) {
        let mut queues = self.queues.borrow_mut();
        queues.retain(|(queue, _)| queue.strong_count() > 0);
        queues.push((Rc::downgrade(queue), handle));
    }

    /// The handle of the window presented at `address`, while it is open.
    pub(crate) fn handle_for(&self, address: PresentationAddress) -> Option<WindowHandle> {
        self.queues.borrow().iter().find_map(|(queue, handle)| {
            let queue = queue.upgrade()?;
            // A source that closed keeps its queue until it is dropped; its
            // handle answers closed, and a closed window has no handle to give.
            // Asked without reading the window: the queues are borrowed here.
            (queue.address == address && handle.is_open()).then(|| handle.clone())
        })
    }

    /// The window presented at `address`, while it is open.
    #[cfg(feature = "native")]
    pub(crate) fn window_for(
        &self,
        address: PresentationAddress,
    ) -> Option<Rc<dyn PlatformWindow>> {
        self.queues.borrow().iter().find_map(|(queue, handle)| {
            let queue = queue.upgrade()?;
            // A closed window keeps its queue until it is dropped; it is not
            // handed out. Asked without reading the window: the queues are
            // borrowed here.
            (queue.address == address && handle.is_open())
                .then(|| queue.window.upgrade())
                .flatten()
        })
    }

    /// The window `id` while a presentation is drawn in it and it is open.
    #[cfg(feature = "native")]
    pub(crate) fn window_with_id(
        &self,
        id: flui_platform::WindowId,
    ) -> Option<Rc<dyn PlatformWindow>> {
        self.queues.borrow().iter().find_map(|(queue, handle)| {
            let window = queue.upgrade()?.window.upgrade()?;
            // A closed window keeps its queue until it is dropped; it is not
            // handed out. Asked without reading the window: the queues are
            // borrowed here.
            (window.id() == id && handle.is_open()).then_some(window)
        })
    }

    /// Queue the close of the window presented at `address` that its close
    /// guard has let through: carried out on the next turn without asking
    /// again. Nothing happens once the window is gone.
    pub(crate) fn close_due(&self, address: PresentationAddress) {
        self.queue_for(address, QueuedOperation::DueClose);
    }

    /// Queue what the window presented at `address` says of the work it holds,
    /// for the next turn. Nothing happens once the window is gone.
    pub(crate) fn unsaved_work(&self, address: PresentationAddress, held: bool) {
        self.queue_for(address, QueuedOperation::UnsavedWork(held));
    }

    fn queue_for(&self, address: PresentationAddress, operation: QueuedOperation) {
        let queue = self
            .queues
            .borrow()
            .iter()
            .filter_map(|(queue, _)| queue.upgrade())
            .find(|queue| queue.address == address);
        if let Some(queue) = queue
            && let Some(window) = queue.window.upgrade()
        {
            queue.push_pending(operation);
            queue.ask_for_turn(&*window);
        }
    }

    fn live_pending(&self) -> Vec<Rc<WindowQueue>> {
        self.queues
            .borrow()
            .iter()
            .filter_map(|(queue, _)| queue.upgrade())
            .filter(|queue| !queue.pending.borrow().is_empty())
            .collect()
    }

    /// Apply every window's pending work. Call on the owner thread, outside any
    /// owner callback: applying may re-enter the window's procedure. A nested
    /// call returns at once and leaves what it finds for the next turn.
    ///
    /// A window whose command panics keeps the rest of its batch and asks for
    /// another turn; the other windows still apply theirs, and the first panic
    /// is raised once every window has had its turn.
    pub(crate) fn apply_pending(&self) {
        if !self.any_pending.get() || self.applying.replace(true) {
            return;
        }
        let _applying = Applying(&self.applying);
        self.any_pending.set(false);
        let mut first = FirstPanic::new();
        for queue in self.live_pending() {
            if first.contain(|| queue.apply_pending()).is_none() {
                first.contain(|| queue.rearm());
            }
            if !queue.pending.borrow().is_empty() {
                self.any_pending.set(true);
            }
        }
        first.resume();
    }
}

/// [`WindowControl`] over one platform window, backed by its queue.
struct HostWindowControl {
    queue: Rc<WindowQueue>,
    /// The last state read while the window was alive.
    last_state: RefCell<WindowState>,
}

impl HostWindowControl {
    fn enqueue(&self, work: QueuedOperation) -> Result<(), SubmitError> {
        let window = self.queue.window.upgrade().ok_or(SubmitError::Closed)?;
        self.queue.push_pending(work);
        self.queue.ask_for_turn(&*window);
        Ok(())
    }
}

impl WindowControl for HostWindowControl {
    fn state(&self) -> WindowState {
        match self.queue.window.upgrade() {
            Some(window) => {
                let state = window.state();
                self.last_state.replace(state.clone());
                state
            }
            None => self.last_state.borrow().clone(),
        }
    }

    fn submit(&self, command: WindowCommand) -> Result<(), SubmitError> {
        let window = self.queue.window.upgrade().ok_or(SubmitError::Closed)?;
        let admitted = command.admit(&window.state().capabilities)?;
        self.enqueue(QueuedOperation::Command(admitted))
    }

    fn request_close(&self, asker: CloseAsker) {
        // A window that is already gone has nothing left to close.
        let _ = self.enqueue(QueuedOperation::Close(asker));
    }
}

/// The window control for the presentation at `address`, registered with
/// `queues` so its commands are applied each owner turn.
pub(crate) fn window_source(
    window: &Rc<dyn PlatformWindow>,
    address: PresentationAddress,
    queues: &WindowCommandQueues,
    wake: Rc<dyn Fn() -> bool>,
    router: Rc<CloseRequestRouter>,
) -> WindowSource {
    let queue = Rc::new(WindowQueue {
        window: Rc::downgrade(window),
        pending: RefCell::new(VecDeque::new()),
        any_pending: Rc::clone(&queues.any_pending),
        address,
        router,
        wake,
    });
    let source = WindowSource::new(HostWindowControl {
        last_state: RefCell::new(window.state()),
        queue: Rc::clone(&queue),
    });
    queues.register(&queue, source.handle());
    source
}

#[cfg(test)]
#[path = "window_control_tests.rs"]
mod tests;
