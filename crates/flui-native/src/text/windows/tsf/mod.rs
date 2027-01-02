//! The Win32 text services: TSF, the input-method path of a FLUI window
//! (ADR-0090 §3; no IMM32).
//!
//! One [`TextServices`] per window activates the thread's `ITfThreadMgr`
//! and associates an empty document manager with the window, so an input
//! method sees "no editable field" until a field takes focus. A focused
//! field gets a document of its own ([`TextStoreHost::focus_store`]): a new
//! document manager and context over a [`TsfStore`] that reads and edits the
//! field's [`TextStore`] under the store's own locks. A grant captures its
//! document, so a lock deferred for one field never reaches the next.
//!
//! **Host operations never run under a TSF call.** A call from TSF into the
//! store can reach application code that moves focus or ends a composition;
//! doing that inline would pop or release the very document whose method is
//! still on the stack. Every COM entry and every host operation counts in
//! the services' `HostQueue`; an operation that arrives while one runs is queued
//! and runs when the outermost entry returns (explicitly, after its body).
//! A queued completion keeps the store it was asked for, and commits that
//! store's composition in place whenever TSF cannot end it.
//!
//! **Application code under a host operation is contained.** Retiring a
//! store's observer, dropping a store, committing in place and logging a
//! diagnostic (a user-installed `tracing` subscriber) run the application's
//! code; a panic there is caught, the operation's native
//! cleanup (association, focus, `Pop`) still runs and the queue behind it
//! still drains. The outermost host operation then raises the first such
//! failure; under a COM entry, which never unwinds into TSF, it is logged,
//! and the log (a user-installed subscriber) is contained too. A composition
//! TSF did not end while such a failure was held is committed in place as
//! the failure is raised, so the commit's own failures come after it.
//!
//! **A field's protection is static status for TSF** (`TS_SS_NOHIDDENTEXT`,
//! read when a document is pushed; `OnStatusChange` carries dynamic status
//! only), so a protection change replaces the field's document with a new
//! one, as a host operation. TSF's composition in the old document is ended
//! first (committed in place if TSF refuses), so the store keeps no
//! composing range that no context owns.
//!
//! Owner-thread only: nothing here is `Send` or `Sync`.

// TSF is COM: direct Win32 calls and `#[implement]` objects have no safe
// wrapper. Every `unsafe` block carries its own `// SAFETY:` comment stating
// the invariant that makes it sound.
#![expect(
    unsafe_code,
    reason = "TSF is COM: direct Win32 calls and `#[implement]` objects have no safe wrapper"
)]

mod document;
mod handwriting;
mod input_scope;
#[cfg(test)]
mod probe;
#[cfg(test)]
mod tests;

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::panic::resume_unwind;
use std::rc::{Rc, Weak};

use flui_foundation::panic::catch;
use flui_platform::text::store::{
    CompositionEnd, OwnerCalls, TextStore, TextStoreHost, TextStoreHostError,
};
use windows::UI::ViewManagement::InputPane;
use windows::Win32::{
    Foundation::HWND,
    System::{
        Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
        WinRT::{IInputPaneInterop, RoGetActivationFactory},
    },
    UI::{
        Input::KeyboardAndMouse::GetFocus,
        TextServices::{
            CLSID_TF_ThreadMgr, ITextStoreACP, ITfContext, ITfContextOwnerCompositionServices,
            ITfDocumentMgr, ITfThreadMgr, TF_POPF_ALL,
        },
    },
};
use windows_core::{HSTRING, IUnknown, Interface};

use self::document::{DocumentState, TsfStore};
use crate::owner::windows::WindowRef;
use crate::owner::windows::WindowScale;
use crate::owner::windows::com_apartment::ComApartment;
use crate::text::host_queue::{HostQueue, StoreCallGuard};

#[cfg(test)]
thread_local! {
    /// Whether this thread was inside its COM apartment when text services
    /// last shut down; `None` before any shutdown. Read by the teardown-order
    /// tests.
    pub(super) static SHUTDOWN_IN_APARTMENT: Cell<Option<bool>> = const { Cell::new(None) };
}

/// A host operation waiting for the COM entry it arrived under to return.
enum HostOp {
    Focus(Option<Rc<dyn TextStore>>),
    /// End the composition in this store, the one focused when the request
    /// was queued.
    CompleteComposition(Rc<dyn TextStore>),
    /// Replace a poisoned document with the empty one.
    DropPoisoned(Rc<DocumentState>),
    /// Replace this document with a new one over the same store, so TSF
    /// reads its static status again (a field's protection changed).
    Reopen(Rc<DocumentState>),
    /// The window is being destroyed: deactivate TSF for it.
    Shutdown,
}

/// Commits in place, when dropped, the compositions TSF did not end while a
/// failure caught earlier in the host operation was held.
///
/// Raising that failure drops it during the failure's unwind, so a failure
/// the commit's owner code parks in the store's gate is marked as parked
/// while unwinding, and the owner's containment orders it behind the one
/// raised (ADR-0142 item 8): the earlier failure stays authoritative.
/// Outside an unwind (a COM entry, which only logs the failure) it commits
/// as any completion does. A commit that panics is discarded under containment
/// (ADR-0281).
struct Recovery(Vec<Rc<dyn TextStore>>);

impl Drop for Recovery {
    fn drop(&mut self) {
        let mut calls = OwnerCalls::new();
        for store in self.0.drain(..) {
            calls.run(|| {
                crate::text::refusal::commit_in_place(&*store);
            });
            calls.retire(store);
        }
    }
}

/// The focused field's TSF document.
struct Document {
    manager: ITfDocumentMgr,
    context: ITfContext,
    state: Rc<DocumentState>,
    /// TSF holds the store through the context; this keeps our own handle.
    tsf_store: ITextStoreACP,
}

/// What a window's text services offer TSF.
enum Serving {
    /// No field: TSF sees the empty document.
    Nothing,
    /// The focused field's document.
    Field(Document),
    /// Shut down: TSF is deactivated for the window, and text input falls
    /// back to `WM_CHAR`.
    Shutdown,
}

/// One window's TSF connection; see the module doc.
pub struct TextServices {
    hwnd: HWND,
    /// The window with its identity, for the documents, which TSF may keep
    /// past the window.
    window: WindowRef,
    /// The window's scale, which a document answers an input method's layout
    /// queries at: the window's own, which its procedure changes.
    scale: WindowScale,
    thread_manager: ITfThreadMgr,
    client_id: u32,
    empty: ITfDocumentMgr,
    serving: RefCell<Serving>,
    queue: HostQueue<HostOp>,
    poisonings: Cell<u8>,
    /// The first panic application code raised under a host operation (a
    /// store's observer retirement or destruction, a commit in place),
    /// caught so the operation's native cleanup still ran. The outermost
    /// host operation raises it once it is done; a COM entry, which must
    /// not unwind into TSF, logs it instead.
    failure: RefCell<Option<Box<dyn Any + Send>>>,
    /// Stores whose composition TSF did not end while `failure` was held:
    /// committed in place when it is raised or logged ([`Recovery`]).
    recovery: RefCell<Vec<Rc<dyn TextStore>>>,
    me: Weak<TextServices>,
    /// Keeps the thread's COM apartment entered until the interfaces above
    /// are released: declared last, so it drops after them, and it may be
    /// the apartment's last holder when the platform went first.
    _apartment: Rc<ComApartment>,
}

/// Associate `manager` with `hwnd` and release the manager it replaces.
/// A window with no previous association answers `S_OK` with no manager,
/// which the bindings report as an error carrying a success code.
///
/// # Safety
///
/// Owner thread of `hwnd`, inside its COM apartment.
unsafe fn associate(
    thread_manager: &ITfThreadMgr,
    hwnd: HWND,
    manager: Option<&ITfDocumentMgr>,
) -> windows_core::Result<()> {
    // SAFETY: the caller's contract; the returned previous manager is
    // AddRef'd for us and released by dropping it here.
    match unsafe { thread_manager.AssociateFocus(hwnd, manager) } {
        Ok(previous) => {
            drop(previous);
            Ok(())
        }
        Err(error) if error.code().is_ok() => Ok(()),
        Err(error) => Err(error),
    }
}

/// Log a failure of application code a host operation reached, where it
/// cannot be raised (a COM entry, the window procedure). The log runs a
/// user-installed subscriber, so it is contained too: nothing unwinds, and
/// the payload is destroyed under containment whatever the subscriber does
/// (ADR-0281).
fn log_failure(payload: Box<dyn Any + Send>) {
    let mut calls = OwnerCalls::new();
    calls.run(|| {
        tracing::error!(
            target: "flui_native::tsf",
            panic = crate::owner::panic_boundary::panic_payload_message(&*payload),
            "application code a TSF document's teardown reached panicked"
        );
    });
    flui_foundation::panic::discard_payload(payload);
    // A failure the diagnostic raised is discarded with the scope.
    drop(calls);
}

/// Whether two COM pointers name the same object.
fn same_object(a: &impl Interface, b: &impl Interface) -> bool {
    match (a.cast::<IUnknown>(), b.cast::<IUnknown>()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

impl TextServices {
    /// Activate TSF for `window`'s thread and associate the empty document
    /// with the window, whose scale is `scale`. The thread must be the
    /// window's owner thread, inside the single-threaded COM apartment
    /// `apartment` holds, which these services keep entered until they are
    /// dropped.
    ///
    /// # Errors
    ///
    /// The COM error of the step that failed; the caller falls back to the
    /// `WM_CHAR` path.
    pub(crate) fn activate(
        window: WindowRef,
        scale: WindowScale,
        apartment: Rc<ComApartment>,
    ) -> windows_core::Result<Rc<Self>> {
        let hwnd = window.hwnd();
        // SAFETY: plain COM calls on this STA thread with no pointer
        // arguments of ours; each result is checked before the next step.
        let (thread_manager, client_id, empty) = unsafe {
            let thread_manager: ITfThreadMgr =
                CoCreateInstance(&CLSID_TF_ThreadMgr, None, CLSCTX_INPROC_SERVER)?;
            let client_id = thread_manager.Activate()?;
            let _ = handwriting::enable_shell_handwriting(&thread_manager);
            let empty = match thread_manager.CreateDocumentMgr() {
                Ok(empty) => empty,
                Err(error) => {
                    let _ = thread_manager.Deactivate();
                    return Err(error);
                }
            };
            if let Err(error) = associate(&thread_manager, hwnd, Some(&empty)) {
                let _ = thread_manager.Deactivate();
                return Err(error);
            }
            (thread_manager, client_id, empty)
        };
        // Owned before anything runs application code: from here a failure
        // drops the services, and their drop deactivates TSF.
        let services = Rc::new_cyclic(|me| Self {
            hwnd: window.hwnd(),
            window,
            scale,
            thread_manager,
            client_id,
            empty,
            serving: RefCell::new(Serving::Nothing),
            queue: HostQueue::new(),
            poisonings: Cell::new(0),
            failure: RefCell::new(None),
            recovery: RefCell::new(Vec::new()),
            me: me.clone(),
            _apartment: apartment,
        });
        // The diagnostic runs a user-installed subscriber: contained, so it
        // cannot unwind through the caller's half-built window.
        drop(catch(|| {
            tracing::debug!(target: "flui_native::tsf", client_id, "ITfThreadMgr activated");
        }));
        Ok(services)
    }

    /// The client id `ITfThreadMgr::Activate` returned, for the probe.
    #[cfg(test)]
    pub(super) fn client_id(&self) -> u32 {
        self.client_id
    }

    /// The thread manager, for the probe's own TSF queries.
    #[cfg(test)]
    pub(super) fn thread_manager(&self) -> &ITfThreadMgr {
        &self.thread_manager
    }

    /// Whether TSF's focus is on the focused field's document.
    #[cfg(test)]
    pub(super) fn document_has_focus(&self) -> bool {
        let manager = match &*self.serving.borrow() {
            Serving::Field(document) => document.manager.clone(),
            Serving::Nothing | Serving::Shutdown => return false,
        };
        // SAFETY: a plain COM call.
        let focus = unsafe { self.thread_manager.GetFocus() };
        focus.is_ok_and(|focus| same_object(&manager, &focus))
    }

    /// The focused document's state, for the window's diagnostics.
    fn focused_state(&self) -> Option<Rc<DocumentState>> {
        match &*self.serving.borrow() {
            Serving::Field(document) => Some(Rc::clone(&document.state)),
            Serving::Nothing | Serving::Shutdown => None,
        }
    }

    fn is_shut_down(&self) -> bool {
        matches!(*self.serving.borrow(), Serving::Shutdown)
    }

    /// The store the host was last told to focus: the newest queued focus
    /// change, else the open document's.
    fn focused_store(&self) -> Option<Rc<dyn TextStore>> {
        let queued = self.queue.newest(|op| match op {
            HostOp::Focus(store) => Some(store.clone()),
            HostOp::CompleteComposition(_)
            | HostOp::DropPoisoned(_)
            | HostOp::Reopen(_)
            | HostOp::Shutdown => None,
        });
        queued.unwrap_or_else(|| self.focused_state().map(|state| Rc::clone(&state.store)))
    }

    /// A COM entry starts: host operations queue until the returned depth is
    /// handed to [`Self::leave`], or dropped as a panic its entry did not
    /// contain unwinds to the entry's boundary, so the depth never stays
    /// raised and the queue is drained by the next host operation.
    fn enter(&self) -> StoreCallGuard<'_> {
        self.enter_host_op()
    }

    /// A COM entry ended; the outermost one runs what was queued under it.
    /// A failure those operations caught cannot be handed back through TSF:
    /// it is logged, not raised. The log runs a user-installed subscriber,
    /// so it is contained too: nothing unwinds into TSF, and the failure's
    /// payload is destroyed under containment whatever the subscriber does.
    fn leave(&self, entered: StoreCallGuard<'_>) {
        drop(entered);
        self.drain_pending();
        if !self.queue.is_entered()
            && let Some((payload, recovery)) = self.take_failure()
        {
            log_failure(payload);
            drop(recovery);
        }
    }

    /// Deactivate the window's text services as its `WM_DESTROY` runs, after
    /// the window's close callbacks (the presentation's own close, which
    /// unfocused its field) and before its context is retired, and release
    /// the window's hold on them.
    ///
    /// Inside a TSF call into a store (application code destroying the window
    /// from a grant), the shutdown is queued like any host operation: the
    /// call's own entry keeps the services alive and shuts them down when it
    /// returns. The window procedure must not unwind, so a failure of the
    /// application code the teardown reaches is logged, not raised, the log
    /// contained as [`Self::leave`]'s is; after a failure the services are
    /// still destroyed, contained (ADR-0281).
    pub(crate) fn retire_with_window(services: Rc<Self>) {
        let mut calls = OwnerCalls::new();
        calls.run(|| {
            services.run_host_op(HostOp::Shutdown);
            services.raise_failure();
        });
        calls.retire(services);
        if let Some(payload) = calls.into_failure() {
            log_failure(payload);
        }
    }

    /// The window's scale, as the documents answer layout queries at it.
    pub(crate) fn scale(&self) -> flui_foundation::geometry::DevicePixelRatio {
        self.scale.ratio()
    }

    /// The window moved, or its DPI changed: the focused field's text sits
    /// somewhere else on the screen. The field's store is told, and reports
    /// `OnLayoutChange` by its own rule, when no lock is held and its gate is
    /// open, since TSF answers with a synchronous lock request; an input
    /// method then moves its candidate window with the text. The store and
    /// the sink are application code and a user-installed `tracing`
    /// subscriber: from the window procedure a failure there is logged, not
    /// raised.
    pub(crate) fn window_moved(&self) {
        let Some(store) = self.focused_state().map(|state| Rc::clone(&state.store)) else {
            return;
        };
        let mut calls = OwnerCalls::new();
        calls.run(|| store.screen_moved());
        calls.retire(store);
        if let Some(payload) = calls.into_failure() {
            log_failure(payload);
        }
    }

    /// Log a host operation's diagnostic. The log runs a user-installed
    /// subscriber, so it is contained like the application code around it:
    /// a panic there is kept for the outermost host operation, behind a
    /// failure already held ([`Self::keep_failure`]), and the operation (its
    /// native cleanup included) goes on.
    fn diagnose(&self, log: impl FnOnce()) {
        if let Err(payload) = catch(log) {
            self.keep_failure(payload.into_payload());
        }
    }

    /// Keep `payload` for the outermost host operation; a later failure is
    /// discarded under containment behind the first.
    fn keep_failure(&self, payload: Box<dyn Any + Send>) {
        let mut failure = self.failure.borrow_mut();
        if failure.is_none() {
            *failure = Some(payload);
        } else {
            drop(failure);
            flui_foundation::panic::discard_payload(payload);
        }
    }

    /// Commit `store`'s composition in place, which TSF did not end: now,
    /// or, while a failure caught earlier in this host operation is held,
    /// when that failure is raised ([`Recovery`]), so the recovery's own
    /// failures are ordered after it.
    fn commit_in_place(&self, store: Rc<dyn TextStore>) {
        if self.failure.borrow().is_some() {
            self.recovery.borrow_mut().push(store);
        } else {
            // A commit queued behind the owner's shut gate runs at its anchor,
            // with the stores the owner focused during the frame.
            crate::text::refusal::commit_in_place(&*store);
        }
    }

    /// The failure held for the outermost host operation, with the commits
    /// held back behind it.
    fn take_failure(&self) -> Option<(Box<dyn Any + Send>, Recovery)> {
        let payload = self.failure.borrow_mut().take()?;
        Some((payload, Recovery(self.recovery.take())))
    }

    /// Raise a failure the host operation that is returning caught, once no
    /// other operation or COM entry is still running under it; the commits
    /// held back behind it run during its unwind.
    fn raise_failure(&self) {
        if !self.queue.is_entered()
            && let Some((payload, recovery)) = self.take_failure()
        {
            let _recovery = recovery;
            resume_unwind(payload);
        }
    }

    /// A call into `state`'s document panicked: switch to the empty
    /// document once the entry returns; after three, stop offering text
    /// input to TSF altogether.
    fn document_poisoned(&self, state: &Rc<DocumentState>) {
        self.poisonings.set(self.poisonings.get().saturating_add(1));
        self.queue.push(HostOp::DropPoisoned(Rc::clone(state)));
    }

    /// `state`'s store changed its protection. TSF reads a document's static
    /// status (`TS_SS_NOHIDDENTEXT`) once, when it is pushed, and
    /// `OnStatusChange` reports dynamic status only, so the document is
    /// replaced by a new one over the same store. A host operation, queued
    /// under a TSF call like any other.
    ///
    /// # Panics
    ///
    /// Resumes the first panic of application code the replacement reached
    /// (the store's observer retirement), once TSF serves the new document.
    fn reopen(&self, state: &Rc<DocumentState>) {
        self.run_host_op(HostOp::Reopen(Rc::clone(state)));
        self.raise_failure();
    }

    fn enter_host_op(&self) -> StoreCallGuard<'_> {
        self.queue.enter()
    }

    fn run_host_op(&self, op: HostOp) {
        let Some(op) = self.queue.defer(op) else {
            return;
        };
        let depth = self.enter_host_op();
        self.apply_contained(op);
        drop(depth);
        self.drain_pending();
    }

    fn drain_pending(&self) {
        while let Some(op) = self.queue.next() {
            let depth = self.enter_host_op();
            self.apply_contained(op);
            drop(depth);
        }
    }

    /// Apply `op`, keeping a panic of the application code it reaches for
    /// the outermost host operation, so the queue behind it still runs.
    fn apply_contained(&self, op: HostOp) {
        if let Err(payload) = catch(|| self.apply(op)) {
            self.keep_failure(payload.into_payload());
        }
    }

    fn apply(&self, op: HostOp) {
        if self.is_shut_down() {
            // A queued completion was answered `Deferred`: with TSF gone,
            // the composition is still committed, in place.
            if let HostOp::CompleteComposition(store) = op {
                self.commit_in_place(store);
            }
            return;
        }
        match op {
            HostOp::Focus(store) => self.apply_focus(store),
            HostOp::CompleteComposition(store) => {
                // Nobody waits for this answer, so whatever TSF did not
                // commit (no document for the store, or a refused lock) is
                // committed in place here, keeping the text.
                if self.terminate_composition(&store) != Some(CompositionEnd::Committed) {
                    self.commit_in_place(store);
                }
            }
            HostOp::Reopen(state) => {
                if self.serves(&state) {
                    self.reopen_document(&state);
                }
            }
            HostOp::DropPoisoned(state) => {
                if self.serves(&state) {
                    self.close_document();
                }
                if self.poisonings.get() >= 3 {
                    self.diagnose(|| {
                        tracing::warn!(
                            target: "flui_native::tsf",
                            "three TSF documents poisoned in this window; text input falls back to WM_CHAR"
                        );
                    });
                    self.shutdown();
                }
            }
            HostOp::Shutdown => self.shutdown(),
        }
    }

    /// Whether `state`'s document is the one TSF is served.
    fn serves(&self, state: &Rc<DocumentState>) -> bool {
        matches!(
            &*self.serving.borrow(),
            Serving::Field(document) if Rc::ptr_eq(&document.state, state)
        )
    }

    /// Replace `state`'s open document with a new one over the same store.
    ///
    /// TSF's composition there is ended first, while the document still
    /// hears `OnEndComposition`: closing marks the document closed before it
    /// is popped, so a composition TSF ended then would leave the store a
    /// composing range no context owns. A termination TSF refuses already
    /// replaced the document ([`Self::terminate_composition`]); the
    /// composition is then committed in place, behind a failure the
    /// replacement's teardown raised ([`Self::commit_in_place`]).
    fn reopen_document(&self, state: &Rc<DocumentState>) {
        let store = Rc::clone(&state.store);
        match self.terminate_composition(&store) {
            Some(CompositionEnd::Committed) => {
                // Host operations the commit's application code asked for
                // are queued behind this one, so the document is still
                // served; checked all the same before it is replaced.
                if self.serves(state) {
                    self.close_document();
                    if let Err(error) = self.open_document(store) {
                        self.diagnose(|| {
                            tracing::warn!(target: "flui_native::tsf", ?error, "could not reopen the TSF document");
                        });
                    }
                }
            }
            Some(_) => self.commit_in_place(store),
            None => {}
        }
    }

    fn apply_focus(&self, store: Option<Rc<dyn TextStore>>) {
        let unchanged = match (&*self.serving.borrow(), &store) {
            (Serving::Field(document), Some(store)) => Rc::ptr_eq(&document.state.store, store),
            (Serving::Nothing, None) => true,
            _ => false,
        };
        if unchanged {
            return;
        }
        let outgoing = match &*self.serving.borrow() {
            Serving::Field(document) => Some(Rc::clone(&document.state.store)),
            Serving::Nothing | Serving::Shutdown => None,
        };
        let needs_commit = outgoing.as_ref().is_some_and(|old_store| {
            matches!(
                self.terminate_composition_without_reopen(old_store),
                Some(CompositionEnd::Abandoned)
            )
        });
        self.close_document();
        if let Some(store) = store
            && let Err(error) = self.open_document(store)
        {
            self.diagnose(|| {
                tracing::warn!(target: "flui_native::tsf", ?error, "could not open a TSF document");
            });
        }
        if needs_commit && let Some(old_store) = outgoing {
            let mut commit_panic = flui_foundation::panic::FirstPanic::new();
            commit_panic.contain(|| self.commit_in_place(old_store));
            if let Some(payload) = commit_panic.into_caught() {
                self.keep_failure(payload.into_payload());
            }
        }
    }

    fn open_document(&self, store: Rc<dyn TextStore>) -> windows_core::Result<()> {
        let state = DocumentState::new(store, self.window, self.me.clone());
        let tsf_store: ITextStoreACP = TsfStore::new(Rc::clone(&state)).into();
        let mut context = None;
        let mut edit_cookie = 0;
        // SAFETY: plain COM calls on this STA thread; `context` and
        // `edit_cookie` are live, writable locals for `CreateContext`.
        let (manager, context) = unsafe {
            let manager = self.thread_manager.CreateDocumentMgr()?;
            manager.CreateContext(
                self.client_id,
                0,
                &tsf_store,
                &raw mut context,
                &raw mut edit_cookie,
            )?;
            let context = context.ok_or(windows::Win32::Foundation::E_UNEXPECTED)?;
            manager.Push(&context)?;
            // The manager `AssociateFocus` returns (the empty one) is
            // released here, by dropping it.
            associate(&self.thread_manager, self.hwnd, Some(&manager))?;
            (manager, context)
        };
        let associated = self.focus_is(&manager);
        // SAFETY: `GetFocus` takes no arguments.
        let window_focused = unsafe { GetFocus() } == self.hwnd;
        if window_focused {
            // SAFETY: a plain COM call on this STA thread.
            unsafe { self.thread_manager.SetFocus(&manager) }?;
        }
        // Served before the diagnostic: TSF is associated with `manager`
        // now, so a subscriber that panics must not leave it unserved, and
        // never popped.
        let focused_after = self.focus_is(&manager);
        *self.serving.borrow_mut() = Serving::Field(Document {
            manager,
            context,
            state,
            tsf_store,
        });
        self.diagnose(|| {
            tracing::debug!(
                target: "flui_native::tsf",
                associated_moved_focus = associated,
                window_focused,
                focused_after,
                "TSF document opened"
            );
        });
        Ok(())
    }

    fn focus_is(&self, manager: &ITfDocumentMgr) -> bool {
        // SAFETY: a plain COM call.
        unsafe { self.thread_manager.GetFocus() }.is_ok_and(|focus| same_object(manager, &focus))
    }

    /// Close the focused document, if any, and serve the empty one.
    fn close_document(&self) {
        let previous = {
            let mut serving = self.serving.borrow_mut();
            match *serving {
                Serving::Field(_) => std::mem::replace(&mut *serving, Serving::Nothing),
                Serving::Nothing | Serving::Shutdown => return,
            }
        };
        if let Serving::Field(document) = previous {
            self.release_document(document);
        }
    }

    /// TSF focus back to the empty manager, then pop and release
    /// everything of `document`.
    ///
    /// Retiring the store's observer, logging a failed `Pop` (a
    /// user-installed subscriber) and dropping the document's hold on the
    /// store run application code: each runs inside one containment, in that
    /// order, so the first panic is the one kept for the outermost host
    /// operation ([`Self::keep_failure`]) and the native cleanup still runs,
    /// so TSF is never left associated with a document the window no longer
    /// serves. After a failure the store is still destroyed, contained
    /// (ADR-0281).
    fn release_document(&self, document: Document) {
        let Document {
            manager,
            context,
            state,
            tsf_store,
        } = document;
        let mut calls = OwnerCalls::new();
        calls.run(|| state.close());
        // SAFETY: plain COM calls on this STA thread.
        let popped = unsafe {
            let _ = associate(&self.thread_manager, self.hwnd, Some(&self.empty));
            if GetFocus() == self.hwnd {
                let _ = self.thread_manager.SetFocus(&self.empty);
            }
            manager.Pop(TF_POPF_ALL)
        };
        if let Err(error) = popped {
            calls.run(|| tracing::debug!(target: "flui_native::tsf", ?error, "Pop failed"));
        }
        drop((context, tsf_store, manager));
        calls.retire(state);
        if let Some(payload) = calls.into_failure() {
            self.keep_failure(payload);
        }
    }

    /// End TSF's composition in `store`'s document; `None` when `store` has
    /// no open document. A refusal replaces the document, which discards
    /// TSF's composition, and answers `Abandoned`.
    fn terminate_composition(&self, store: &Rc<dyn TextStore>) -> Option<CompositionEnd> {
        let context = match &*self.serving.borrow() {
            Serving::Field(document) if Rc::ptr_eq(&document.state.store, store) => {
                document.context.clone()
            }
            _ => return None,
        };
        let services: windows_core::Result<ITfContextOwnerCompositionServices> = context.cast();
        // SAFETY: a plain COM call; `None` asks TSF to end every composition.
        let terminated = services.and_then(|services| unsafe {
            services
                .TerminateComposition(None::<&windows::Win32::UI::TextServices::ITfCompositionView>)
        });
        // The diagnostics are contained ([`Self::diagnose`]): a panicking
        // subscriber must not skip the replacement, or the answer that
        // makes the caller commit the abandoned composition in place.
        match terminated {
            Ok(()) => {
                self.diagnose(|| {
                    tracing::debug!(target: "flui_native::tsf", "TerminateComposition committed");
                });
                Some(CompositionEnd::Committed)
            }
            Err(error) => {
                self.diagnose(|| {
                    tracing::debug!(
                        target: "flui_native::tsf",
                        ?error,
                        "TerminateComposition refused; the document is replaced"
                    );
                });
                self.close_document();
                if let Err(error) = self.open_document(Rc::clone(store)) {
                    self.diagnose(|| {
                        tracing::warn!(target: "flui_native::tsf", ?error, "could not reopen the TSF document");
                    });
                }
                Some(CompositionEnd::Abandoned)
            }
        }
    }

    /// End TSF's composition without reopening the document on refusal (for
    /// callers about to close or shut down the document immediately).
    fn terminate_composition_without_reopen(
        &self,
        store: &Rc<dyn TextStore>,
    ) -> Option<CompositionEnd> {
        let context = match &*self.serving.borrow() {
            Serving::Field(document) if Rc::ptr_eq(&document.state.store, store) => {
                document.context.clone()
            }
            _ => return None,
        };
        let services: windows_core::Result<ITfContextOwnerCompositionServices> = context.cast();
        // SAFETY: a plain COM call; `None` asks TSF to end every composition.
        let terminated = services.and_then(|services| unsafe {
            services
                .TerminateComposition(None::<&windows::Win32::UI::TextServices::ITfCompositionView>)
        });
        match terminated {
            Ok(()) => {
                self.diagnose(|| {
                    tracing::debug!(target: "flui_native::tsf", "TerminateComposition committed");
                });
                Some(CompositionEnd::Committed)
            }
            Err(error) => {
                self.diagnose(|| {
                    tracing::debug!(
                        target: "flui_native::tsf",
                        ?error,
                        "TerminateComposition refused during teardown"
                    );
                });
                Some(CompositionEnd::Abandoned)
            }
        }
    }

    /// Close the document, release the empty one and deactivate TSF for
    /// the window. Idempotent.
    pub(super) fn shutdown(&self) {
        let outgoing = match &*self.serving.borrow() {
            Serving::Shutdown => return,
            Serving::Field(document) => Some(Rc::clone(&document.state.store)),
            Serving::Nothing => None,
        };
        let needs_commit = outgoing.as_ref().is_some_and(|old_store| {
            matches!(
                self.terminate_composition_without_reopen(old_store),
                Some(CompositionEnd::Abandoned)
            )
        });
        match self.serving.replace(Serving::Shutdown) {
            Serving::Shutdown => return,
            Serving::Field(document) => self.release_document(document),
            Serving::Nothing => {}
        }
        #[cfg(test)]
        SHUTDOWN_IN_APARTMENT.set(Some(
            crate::owner::windows::com_apartment::thread_in_apartment(),
        ));
        // SAFETY: plain COM calls on this STA thread.
        let deactivated = unsafe {
            let _ = associate(&self.thread_manager, self.hwnd, None);
            self.thread_manager.Deactivate()
        };
        if let Err(error) = deactivated {
            self.diagnose(|| {
                tracing::debug!(target: "flui_native::tsf", ?error, "Deactivate failed");
            });
        }
        if needs_commit && let Some(old_store) = outgoing {
            let mut commit_panic = flui_foundation::panic::FirstPanic::new();
            commit_panic.contain(|| self.commit_in_place(old_store));
            if let Some(payload) = commit_panic.into_caught() {
                self.keep_failure(payload.into_payload());
            }
        }
    }
}

impl std::fmt::Debug for TextServices {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextServices").finish_non_exhaustive()
    }
}

impl TextStoreHost for TextServices {
    /// Queued when called under a TSF call into a store.
    ///
    /// # Panics
    ///
    /// Resumes the first panic of application code the change reached (the
    /// previous store's observer retirement), once TSF serves the new
    /// document or the empty one.
    fn focus_store(&self, store: Option<Rc<dyn TextStore>>) {
        self.run_host_op(HostOp::Focus(store));
        self.raise_failure();
    }

    /// `Deferred` when the request is queued behind a TSF call in progress:
    /// the queue keeps `store` and commits its composition in place if TSF
    /// then cannot end it, or has shut down.
    fn complete_composition(
        &self,
        store: &Rc<dyn TextStore>,
    ) -> Result<CompositionEnd, TextStoreHostError> {
        if self.is_shut_down() {
            return Err(flui_platform::Unsupported::new(
                flui_platform::UnsupportedReason::NoWindow,
            )
            .into());
        }
        if !self
            .focused_store()
            .is_some_and(|focused| Rc::ptr_eq(&focused, store))
        {
            return Err(TextStoreHostError::NotFocused);
        }
        if self
            .queue
            .defer(HostOp::CompleteComposition(Rc::clone(store)))
            .is_none()
        {
            return Ok(CompositionEnd::Deferred);
        }
        let depth = self.enter_host_op();
        let end = catch(|| self.terminate_composition(store)).unwrap_or_else(|payload| {
            self.keep_failure(payload.into_payload());
            None
        });
        drop(depth);
        self.drain_pending();
        if !self.queue.is_entered() && self.failure.borrow().is_some() {
            // The answer does not reach the caller: what TSF did not commit
            // is committed in place as the failure is raised, behind it.
            if end != Some(CompositionEnd::Committed) {
                self.commit_in_place(Rc::clone(store));
            }
            self.raise_failure();
        }
        // Focused but without a document: opening it failed, so TSF holds
        // no composition there.
        end.ok_or(TextStoreHostError::NotFocused)
    }

    /// Ask the Windows touch keyboard (`InputPane`) to reopen for the focused
    /// field (for example when a tablet user dismissed `TabTip` and tapped the
    /// still-focused field again). Desktop hardware keyboards ignore the hint.
    fn show_keyboard(&self, store: &Rc<dyn TextStore>) {
        if self.is_shut_down() {
            return;
        }
        let is_focused_store = self
            .focused_store()
            .is_some_and(|focused| Rc::ptr_eq(&focused, store));
        if !is_focused_store {
            return;
        }
        // SAFETY: `GetFocus` takes no pointers and queries this thread's focus window.
        if unsafe { GetFocus() } != self.hwnd {
            return;
        }
        let _ = try_show_touch_keyboard(self.hwnd);
    }
}

/// Ask WinRT `InputPane` to show the touch keyboard for `hwnd`.
///
/// Returns `true` when the system accepted the request; returns `false` on
/// desktop machines without a touch keyboard, on builds before 1607
/// (`IInputPane2`), or when `hwnd` is invalid.
fn try_show_touch_keyboard(hwnd: HWND) -> bool {
    if hwnd.0.is_null() {
        return false;
    }
    let try_show = || -> windows_core::Result<bool> {
        // SAFETY: `RoGetActivationFactory` activates the WinRT `InputPane` interop
        // factory on this STA thread, and `GetForWindow` takes `hwnd` by value.
        unsafe {
            let interop: IInputPaneInterop =
                RoGetActivationFactory(&HSTRING::from("Windows.UI.ViewManagement.InputPane"))?;
            let pane: InputPane = interop.GetForWindow(hwnd)?;
            pane.TryShow()
        }
    };
    try_show().unwrap_or(false)
}

impl Drop for TextServices {
    fn drop(&mut self) {
        self.shutdown();
        if let Some((payload, recovery)) = self.take_failure() {
            if std::thread::panicking() {
                drop(recovery);
                flui_foundation::panic::discard_payload(payload);
            } else {
                let _recovery = recovery;
                resume_unwind(payload);
            }
        }
    }
}

#[cfg(test)]
mod input_pane_tests {
    use windows::Win32::Foundation::HWND;

    use super::try_show_touch_keyboard;

    #[test]
    fn null_hwnd_never_shows_touch_keyboard_and_does_not_panic() {
        assert!(!try_show_touch_keyboard(HWND::default()));
    }
}
