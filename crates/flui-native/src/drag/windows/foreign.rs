//! The data of a drag that another apartment serves, read on threads of its
//! own.
//!
//! The data object of a drag from another application is a proxy: a call on it
//! goes to the thread that owns the object, which answers when it comes back
//! to its message loop, if ever. So the owner thread fetches nothing from one.
//! Each read runs on a thread of the multithreaded apartment ([`ForeignReads`],
//! under the places and deadlines of [`crate::drag::reads`]), which reaches the
//! object through the process's global interface table ([`ForeignObject`]), is
//! cancelled when nobody waits for it, and decodes what it fetched there too.
//!
//! OLE lets a source take its data back once `DoDragDrop` returns, which is
//! when the target's `Drop` does. A source that implements
//! `IDataObjectAsyncCapability` keeps it for longer: `Drop` starts an operation
//! ([`ForeignReads::start_operation`]) that ends when the last read has let go
//! of the object, with the drop's effect only if its target had the data
//! ([`ForeignObject::conclude`]). A source that has not said so by the time the drop
//! returns takes the data back ([`ForeignObject::drop_returns`]), so until it does
//! the drop waits for its target to be done ([`ForeignReads::wait`]), its thread
//! running messages meanwhile.

use std::num::NonZeroU64;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock, mpsc};
use std::time::{Duration, Instant};

use flui_foundation::DataTransferId;
use flui_foundation::sync::CrossThreadMutex;
use flui_platform::transfer::{
    DropConclusion, RepresentationDescriptor, TransferError, TransferLimits, TransferPayload,
    TransferRequest,
};
use rustc_hash::FxHashMap;
use windows::Win32::{
    Foundation::{
        E_ABORT, E_POINTER, HANDLE, RPC_E_CALL_REJECTED, RPC_E_SERVERCALL_RETRYLATER, S_OK,
    },
    System::{
        Com::{
            CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCancelCall, CoCreateInstance,
            CoDisableCallCancellation, CoEnableCallCancellation, CoInitializeEx, CoUninitialize,
            IClientSecurity, IDataObject, IGlobalInterfaceTable,
        },
        Ole::{DROPEFFECT, DROPEFFECT_NONE},
        Threading::{CreateEventW, GetCurrentThreadId, SetEvent},
    },
    UI::Shell::IDataObjectAsyncCapability,
};
use windows_core::{GUID, HRESULT, Interface as _};

use super::crossing::NativeFormat;
use super::{Medium, decoded};
use crate::drag::reads::{self, After, ReadSource, Reads};
use crate::host::{MAX_TRANSFERS, TRANSFER_TIMEOUT};
use crate::owner::windows::deadline_wait::wait_running_messages;

#[cfg(test)]
pub(super) mod testing;
#[cfg(test)]
mod tests;

/// `CLSID_StdGlobalInterfaceTable`: COM's one table of the process.
const GLOBAL_INTERFACE_TABLE: GUID = GUID::from_u128(0x00000323_0000_0000_c000_000000000046);

/// How long a thread waits before it asks again a source whose own thread refused
/// its call for now, as its message filter may while it runs a drag.
const BUSY_RETRY: Duration = Duration::from_millis(50);

/// How long a drop waits for its source to say whether it outlives its drag,
/// before it asks for the data. The windows draw nothing meanwhile, so it is
/// short; a source busy for longer is waited for once the drop is told, with
/// frames running.
const START_GRACE: Duration = Duration::from_millis(50);

/// How often, and how many times at most, a cancellation is tried again while
/// the read it is for has not entered its next call: COM cancels a call in
/// progress and none to come.
const CANCEL_RETRY: Duration = Duration::from_millis(50);
const CANCEL_TRIES: u32 = 20;

/// Whether a call on `object` leaves the calling thread for the apartment that
/// serves it: only the proxy COM stands in front of an object of another
/// apartment lets its client set the security of its calls.
pub(super) fn is_foreign(object: &IDataObject) -> bool {
    object.cast::<IClientSecurity>().is_ok()
}

/// The calling thread's stay in the multithreaded apartment, where a call may
/// block without a message loop. On a thread that is in an apartment of its
/// own it changes nothing.
struct MultithreadedApartment {
    entered: bool,
}

impl MultithreadedApartment {
    fn enter() -> Self {
        // SAFETY: no pointer argument; the result says whether this call must
        // be balanced, which `Drop` does.
        let entered = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
        Self { entered }
    }
}

impl Drop for MultithreadedApartment {
    fn drop(&mut self) {
        if self.entered {
            // SAFETY: balances the success of `enter` on this thread: the
            // guard is a local of the function that made it, which holds no
            // interface past it.
            unsafe { CoUninitialize() };
        }
    }
}

/// The process's global interface table, reached from the calling thread's
/// apartment.
fn interface_table() -> windows_core::Result<IGlobalInterfaceTable> {
    // SAFETY: the class is COM's own and served in this process; the pointer
    // argument is the documented absence of an outer object.
    unsafe { CoCreateInstance(&GLOBAL_INTERFACE_TABLE, None, CLSCTX_INPROC_SERVER) }
}

/// A data object of another apartment, by its entry in the process's global
/// interface table: a number, which every thread may hold and turn into a
/// proxy of its own.
#[derive(Debug)]
pub(super) struct ForeignObject {
    cookie: u32,
    /// What is settled of the source's serving past its drag: the drop effect of
    /// the operation it started for that, which ends with this value, or `None`
    /// where it takes the data back, since it said so or the drop returned before
    /// it said anything ([`Self::drop_returns`]).
    operation: OnceLock<Option<DROPEFFECT>>,
    /// What became of the drop, once its target is done with it.
    conclusion: OnceLock<DropConclusion>,
}

impl ForeignObject {
    /// Enter `object`, a proxy of the calling thread's, into the table.
    ///
    /// # Errors
    ///
    /// The failure of the table, which leaves nothing entered.
    pub(super) fn try_new(object: &IDataObject) -> windows_core::Result<Self> {
        let table = interface_table()?;
        // SAFETY: both interfaces are live and of this thread's apartment, and
        // `object` implements the interface it is entered as.
        let cookie = unsafe { table.RegisterInterfaceInGlobal(object, &IDataObject::IID) }?;
        Ok(Self {
            cookie,
            operation: OnceLock::new(),
            conclusion: OnceLock::new(),
        })
    }

    /// The object, for the calling thread's apartment.
    fn object(&self) -> windows_core::Result<IDataObject> {
        entered(self.cookie)
    }

    /// Whether the source serves the object past its drag, as it answered
    /// [`ForeignReads::start_operation`]; `false` until that is settled.
    pub(super) fn outlives_drag(&self) -> bool {
        matches!(self.operation.get(), Some(Some(_)))
    }

    /// The target is done with the drop, which its source is told as the operation it
    /// started ends.
    pub(super) fn conclude(&self, conclusion: DropConclusion) {
        let _ = self.conclusion.set(conclusion);
    }

    /// How an operation of a drop with `effect` ends: with that effect where the target
    /// has the data, since a source told of a move deletes its own, and else aborted.
    fn ending(&self, effect: DROPEFFECT) -> Ending {
        match self.conclusion.get() {
            Some(DropConclusion::Taken) => Ending {
                result: S_OK,
                effect,
            },
            Some(DropConclusion::Failed) | None => Ending {
                result: E_ABORT,
                effect: DROPEFFECT_NONE,
            },
        }
    }

    /// The drop returns to its source, which takes the data back now unless it has
    /// started an operation: it is not asked for one any more.
    pub(super) fn drop_returns(&self) {
        let _ = self.operation.set(None);
    }

    /// Ask the source to keep serving the object after its `DoDragDrop`
    /// returns, until the last holder of this value lets go of it, when the
    /// source is told the drop had `effect`. The source answers when it likes, and
    /// is asked until the drop returns.
    fn ask_to_outlive(&self, effect: DROPEFFECT) {
        let unsettled = || self.operation.get().is_none();
        let started = unless_busy(unsettled, || {
            let capability = self.object()?.cast::<IDataObjectAsyncCapability>()?;
            // SAFETY: calls on a live interface of this thread's apartment; the
            // bind context is reserved and must be absent.
            unsafe {
                // The drop may return while the source answers the first call.
                let starts = capability.GetAsyncMode()?.as_bool() && unsettled();
                if starts {
                    capability.StartOperation(None)?;
                }
                Ok(starts)
            }
        });
        let started = matches!(started, Some(Ok(true)));
        if self.operation.set(started.then_some(effect)).is_err() && started {
            // The drop returned while the source started it.
            end_operation(self.cookie, self.ending(effect), TRANSFER_TIMEOUT);
        }
    }
}

/// Make `call` again while its source refuses it for now, as its message filter
/// may while it runs its drag, for as long as the answer is `wanted`; `None` once
/// it is not.
fn unless_busy<T>(
    mut wanted: impl FnMut() -> bool,
    mut call: impl FnMut() -> windows_core::Result<T>,
) -> Option<windows_core::Result<T>> {
    while wanted() {
        match call() {
            Err(error)
                if matches!(
                    error.code(),
                    RPC_E_CALL_REJECTED | RPC_E_SERVERCALL_RETRYLATER
                ) =>
            {
                #[expect(
                    clippy::disallowed_methods,
                    reason = "ADR-0634: COM answers a busy application's caller with a retry later, and no event"
                )]
                std::thread::sleep(BUSY_RETRY);
            }
            answer => return Some(answer),
        }
    }
    None
}

/// What a source is told of an operation it started.
#[derive(Clone, Copy)]
struct Ending {
    result: HRESULT,
    effect: DROPEFFECT,
}

/// Tell the source of the object entered under `cookie` that the operation it
/// started is over, as `ending` says. It is asked again while it refuses
/// the call for now, until `patience` is over.
fn end_operation(cookie: u32, ending: Ending, patience: Duration) {
    let until = Instant::now() + patience;
    let mut asked = false;
    let ended = unless_busy(
        || !std::mem::replace(&mut asked, true) || Instant::now() < until,
        || {
            let capability = entered(cookie)?.cast::<IDataObjectAsyncCapability>()?;
            // SAFETY: a call on a live interface of this thread's apartment; the
            // bind context is reserved.
            unsafe { capability.EndOperation(ending.result, None, ending.effect.0) }
        },
    );
    match ended {
        Some(Ok(())) => {}
        Some(Err(error)) => {
            tracing::debug!(%error, "a drop's source was not told its data was read");
        }
        None => tracing::debug!("a drop's source is too busy to be told its data was read"),
    }
}

/// The object entered under `cookie`, for the calling thread's apartment.
fn entered(cookie: u32) -> windows_core::Result<IDataObject> {
    let table = interface_table()?;
    let mut object: Option<IDataObject> = None;
    // SAFETY: the table's interface is of this thread's apartment, and a
    // cookie it does not hold is refused. On success the call writes one owned
    // interface of the type its identifier names into `object`, a live local
    // whose `None` is the null pointer.
    unsafe {
        table.GetInterfaceFromGlobal(cookie, &IDataObject::IID, (&raw mut object).cast())?;
    }
    object.ok_or_else(|| E_POINTER.into())
}

impl Drop for ForeignObject {
    /// Ends its operation and takes it out of the table on a thread of their
    /// own: both call the source, which may no longer answer. A source that
    /// never does holds that one thread, and starts no other drag.
    fn drop(&mut self) {
        let operation = self.operation.take().flatten();
        let mut last = LastCalls {
            cookie: self.cookie,
            operation: operation.map(|effect| self.ending(effect)),
            patience: Duration::ZERO,
        };
        // A thread that cannot start drops the closure, which makes the calls here:
        // once each, since this thread may be the windows'.
        let started = std::thread::Builder::new()
            .name("flui-drop-end".to_owned())
            .spawn(move || {
                last.patience = TRANSFER_TIMEOUT;
                drop(last);
            });
        if let Err(error) = started {
            tracing::warn!(%error, "no thread to let go of a drop's data object");
        }
    }
}

/// The calls that let go of a [`ForeignObject`], made as it is dropped.
struct LastCalls {
    cookie: u32,
    operation: Option<Ending>,
    /// How long a source that refuses to be told for now is asked again.
    patience: Duration,
}

impl Drop for LastCalls {
    fn drop(&mut self) {
        let _apartment = MultithreadedApartment::enter();
        if let Some(ending) = self.operation {
            end_operation(self.cookie, ending, self.patience);
        }
        let revoked = interface_table().and_then(|table| {
            // SAFETY: the interface is of this thread's apartment, and the
            // cookie's one owner revokes it once.
            unsafe { table.RevokeInterfaceFromGlobal(self.cookie) }
        });
        if let Err(error) = revoked {
            tracing::debug!(%error, "a drop's data object was not released");
        }
    }
}

/// A read of one representation of a [`ForeignObject`].
#[derive(Debug)]
pub(super) struct ObjectRead {
    pub(super) object: Arc<ForeignObject>,
    pub(super) native: NativeFormat,
    pub(super) descriptor: RepresentationDescriptor,
    pub(super) limits: TransferLimits,
}

/// The reads of the drags' foreign objects. Each of their threads holds a
/// clone.
#[derive(Clone)]
pub(super) struct ForeignReads(Arc<Shared>);

struct Shared {
    reads: CrossThreadMutex<Reads<ObjectRead>>,
    /// The threads inside a source, by the ticket of their read: whom a
    /// cancellation is for.
    calling: CrossThreadMutex<FxHashMap<NonZeroU64, u32>>,
    /// How many threads ask a source to outlive its drag.
    asking: AtomicUsize,
    /// Set as a source answers [`ForeignReads::start_operation`] and as a target
    /// concludes a drop ([`ForeignReads::look_again`]), for a drop that waits for
    /// either; made by the first that does.
    settled: OnceLock<OwnedHandle>,
}

impl ForeignReads {
    pub(super) fn new() -> Self {
        Self(Arc::new(Shared {
            reads: CrossThreadMutex::new(Reads::default()),
            calling: CrossThreadMutex::new(FxHashMap::default()),
            asking: AtomicUsize::new(0),
            settled: OnceLock::new(),
        }))
    }

    /// A request for what `read` reads of the live offer `offer`.
    pub(super) fn request(&self, offer: DataTransferId, read: ObjectRead) -> TransferRequest {
        let mut after = After::default();
        let request = self
            .0
            .reads
            .lock()
            .ask(offer, read, Instant::now(), &mut after);
        reads::run(self, after);
        request
    }

    /// `offer` retired: its requests are answered
    /// [`TransferError::SourceGone`].
    pub(super) fn retire(&self, offer: DataTransferId) {
        let mut after = After::default();
        self.0.reads.lock().retire(offer, &mut after);
        reads::run(self, after);
    }

    /// Whether a request for `offer` is still to be answered.
    #[cfg(test)]
    pub(super) fn owes(&self, offer: DataTransferId) -> bool {
        self.0.reads.lock().owes(offer)
    }

    /// Ask the source of `object`, dropped with `effect`, to keep serving it
    /// past its drag, which [`ForeignObject::outlives_drag`] then tells. Called
    /// inside the target's `Drop`, before anything is read for it.
    ///
    /// A source inside a fetch, one asked for while the drag was over the
    /// window, takes no other call until it has served it, so a thread of its
    /// own asks. Any other source waits for the drop to return and answers at
    /// once: this waits [`START_GRACE`] for that, so that the question goes
    /// ahead of the reads the drop is about to ask for.
    ///
    /// A source that never answers keeps its thread, so [`MAX_TRANSFERS`] ask at a
    /// time, and a drop past them is one whose source is not asked.
    ///
    /// # Errors
    ///
    /// The system's, when it starts no thread: the source is not asked.
    pub(super) fn start_operation(
        &self,
        object: &Arc<ForeignObject>,
        effect: DROPEFFECT,
    ) -> std::io::Result<()> {
        let Some(place) = AskingPlace::take(&self.0) else {
            object.drop_returns();
            return Ok(());
        };
        let (reads, dropped) = (self.clone(), Arc::clone(object));
        let (told, answered) = mpsc::channel();
        let asking = std::thread::Builder::new()
            .name("flui-drop-start".to_owned())
            .spawn(move || {
                let _apartment = MultithreadedApartment::enter();
                dropped.ask_to_outlive(effect);
                // Nobody listens past the grace.
                let _ = told.send(());
                reads.look_again();
                drop(place);
            });
        if let Err(error) = asking {
            object.drop_returns();
            return Err(error);
        }
        let _ = answered.recv_timeout(START_GRACE);
        Ok(())
    }

    /// Wait until `done`, for as long as a request may take, looking again as a
    /// target concludes a drop ([`Self::look_again`]) and as a source answers
    /// [`Self::start_operation`], and running the calling thread's messages and
    /// the calls made to its objects meanwhile. They may run any code of the
    /// application, so the caller holds no borrow.
    pub(super) fn wait(&self, done: impl Fn() -> bool) {
        let until = Instant::now() + TRANSFER_TIMEOUT;
        let Some(settled) = self.settled_event() else {
            return;
        };
        while !done()
            && wait_running_messages(settled, until.saturating_duration_since(Instant::now()))
        {
        }
        // A drop taken while an earlier one waited took that one's signals
        // too: it looks again.
        self.look_again();
    }

    /// What a waiting drop waits for may have come: it looks again.
    pub(super) fn look_again(&self) {
        if let Some(event) = self.0.settled.get() {
            // SAFETY: the event is `self`'s own, live for the call.
            if let Err(error) = unsafe { SetEvent(HANDLE(event.as_raw_handle())) } {
                tracing::warn!(%error, "a drop was not told that it may return");
            }
        }
    }

    /// The event [`Self::wait`] waits on, set by [`Self::look_again`];
    /// `None`, logged, when the system refused one.
    fn settled_event(&self) -> Option<HANDLE> {
        if self.0.settled.get().is_none() {
            // SAFETY: an unnamed auto-reset event; no pointers.
            match unsafe { CreateEventW(None, false, false, None) } {
                Ok(event) => {
                    // SAFETY: a successful `CreateEventW` hands over this
                    // unique handle, which `OwnedHandle` closes once.
                    let event = unsafe { OwnedHandle::from_raw_handle(event.0) };
                    // Only the owner thread waits, so nothing set it meanwhile.
                    let _ = self.0.settled.set(event);
                }
                Err(error) => {
                    tracing::warn!(%error, "a drop does not wait for its data: no event");
                }
            }
        }
        self.0
            .settled
            .get()
            .map(|event| HANDLE(event.as_raw_handle()))
    }

    /// Whether the read under `ticket` is still waited for.
    fn wants(&self, ticket: NonZeroU64) -> bool {
        self.0.reads.lock().wants(ticket)
    }

    /// How many reads are inside a source.
    #[cfg(test)]
    fn inside(&self) -> usize {
        self.0.calling.lock().len()
    }
}

impl ReadSource for ForeignReads {
    type Held = Reads<ObjectRead>;

    fn held(&self) -> &CrossThreadMutex<Reads<ObjectRead>> {
        &self.0.reads
    }

    fn read(&self, ticket: NonZeroU64, read: ObjectRead) -> Result<TransferPayload, TransferError> {
        let _apartment = MultithreadedApartment::enter();
        let _cancellable = Cancellable::enter(&self.0, ticket);
        let object = read
            .object
            .object()
            .map_err(|_| TransferError::SourceGone)?;
        // Asked before each call: a cancellation reaches only one in progress.
        let medium = unless_busy(|| self.wants(ticket), || Medium::of(&object, &read.native))
            .and_then(Result::ok)
            .ok_or(TransferError::SourceGone)?;
        let bytes = medium.bytes(read.limits)?;
        // The source's memory, which nothing below reads.
        drop(medium);
        decoded(&read.native, &read.descriptor, read.limits, &bytes)
    }

    /// COM asks the source to give the call up and, whether it does or not,
    /// brings the calling thread back.
    fn cancel(&self, ticket: NonZeroU64) {
        for _ in 0..CANCEL_TRIES {
            {
                // Held over the call, so that the thread is still the read's:
                // its number may name another thread once it has ended.
                let calling = self.0.calling.lock();
                let Some(thread) = calling.get(&ticket) else {
                    return;
                };
                // SAFETY: no pointers; the call only marks the thread's call
                // in progress, and with no time to wait returns at once.
                if unsafe { CoCancelCall(*thread, 0) }.is_ok() {
                    return;
                }
            }
            #[expect(
                clippy::disallowed_methods,
                reason = "ADR-0634: COM does not tell when a thread enters a call that can be cancelled"
            )]
            std::thread::sleep(CANCEL_RETRY);
        }
        tracing::debug!("a read of a drop is in no call that can be cancelled");
    }
}

/// One of the [`MAX_TRANSFERS`] places of the threads that ask a source to outlive
/// its drag, held until its thread is out of the source.
struct AskingPlace(Arc<Shared>);

impl AskingPlace {
    fn take(shared: &Arc<Shared>) -> Option<Self> {
        shared
            .asking
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |asking| {
                (asking < MAX_TRANSFERS).then_some(asking + 1)
            })
            .is_ok()
            .then(|| Self(Arc::clone(shared)))
    }
}

impl Drop for AskingPlace {
    fn drop(&mut self) {
        self.0.asking.fetch_sub(1, Ordering::Relaxed);
    }
}

/// The calling thread's calls can be cancelled, as the read under its ticket.
struct Cancellable<'a> {
    shared: &'a Shared,
    ticket: NonZeroU64,
    enabled: bool,
}

impl<'a> Cancellable<'a> {
    fn enter(shared: &'a Shared, ticket: NonZeroU64) -> Self {
        // SAFETY: the reserved argument is absent; `Drop` balances a success.
        let enabled = unsafe { CoEnableCallCancellation(None) }.is_ok();
        // SAFETY: no arguments; the number of the calling thread.
        let thread = unsafe { GetCurrentThreadId() };
        shared.calling.lock().insert(ticket, thread);
        Self {
            shared,
            ticket,
            enabled,
        }
    }
}

impl Drop for Cancellable<'_> {
    fn drop(&mut self) {
        self.shared.calling.lock().remove(&self.ticket);
        if self.enabled {
            // SAFETY: the reserved argument is absent; balances the success of
            // `enter` on this thread.
            let _ = unsafe { CoDisableCallCancellation(None) };
        }
    }
}
