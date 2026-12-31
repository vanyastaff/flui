//! Instance-owned admission and submission retirement for prepared IR resources.
//!
//! The domain admits submissions and counts the prepared objects they carry; it
//! counts no bytes. Every byte the engine keeps is charged once, by the holder
//! that made it, to the painter's `MemoryLedger` (ADR-0461 §1), which learns from
//! [`DeviceDomain::completed_submission`] when a retired object's last submission
//! is done.

use crate::device::frame_errors::{CapturedFault, ErrorWindow, FrameErrors};
use crate::device::pipeline_table::PipelineTable;
use crate::device::watch::{DeviceWatch, EngineCall, EngineCaller};
use crate::error::Error;

use flui_foundation::{
    AtomicIdMint,
    panic::{FirstPanic, catch},
    sync::{CrossThreadMutex, CrossThreadMutexGuard},
};

use std::any::Any;
use std::num::NonZeroU64;
use std::sync::{Arc, Weak};

/// Keep-alive handle for a submitted resource whose lifetime must outlast the
/// GPU submission that references it (ADR-0458 §3 M5).
#[derive(Clone, Debug)]
pub(crate) struct SubmittedKeepAlive {
    domain: Weak<DeviceDomain>,
    _resource: Arc<dyn Any + Send + Sync>,
}

impl SubmittedKeepAlive {
    pub(crate) fn new(domain: Weak<DeviceDomain>, resource: Arc<dyn Any + Send + Sync>) -> Self {
        Self {
            domain,
            _resource: resource,
        }
    }

    pub(crate) fn is_for_domain(&self, domain: &DeviceDomain) -> bool {
        self.domain.as_ptr() == std::ptr::from_ref(domain)
    }
}

/// Process-wide mint for [`DeviceDomain`] identities (ADR-0313).
static DEVICE_DOMAIN_IDS: AtomicIdMint<NonZeroU64> = AtomicIdMint::new();

/// The prepared objects a reservation admits: GPU objects a frame makes and
/// submission metadata. A count, not bytes: the bytes are the ledger's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct PreparedCost {
    pub(crate) objects: usize,
}

impl PreparedCost {
    /// A reservation of `objects` prepared objects.
    pub(crate) const fn objects(objects: usize) -> Self {
        Self { objects }
    }

    fn checked_add(self, other: Self) -> Option<Self> {
        Some(Self {
            objects: self.objects.checked_add(other.objects)?,
        })
    }

    fn saturating_sub(self, other: Self) -> Self {
        Self {
            objects: self.objects.saturating_sub(other.objects),
        }
    }

    fn fits(self, cap: Self) -> bool {
        self.objects <= cap.objects
    }
}

/// The ordinal of a submission the domain made, from 1; `0` names none, so a
/// charge retired before any submission is released at once.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct SubmissionSerial(u64);

impl SubmissionSerial {
    #[cfg(test)]
    pub(crate) const fn new(serial: u64) -> Self {
        Self(serial)
    }
}

/// How many GPU objects a device's frames prepare at once: past it a frame is refused.
pub(crate) const MAX_PREPARED_OBJECTS: usize = 65_536;

#[derive(Clone, Copy, Debug)]
pub(crate) struct PreparedIrLimits {
    pub(crate) cost: PreparedCost,
    /// Prior queued-work backlog window, not the active frame work allowance.
    pub(crate) submissions: usize,
    pub(crate) frame_submissions: usize,
}

impl Default for PreparedIrLimits {
    fn default() -> Self {
        let cost = PreparedCost::objects(MAX_PREPARED_OBJECTS);
        Self {
            cost,
            submissions: 64,
            // One callback metadata object per submission; cumulative work
            // cannot exceed the prepared object profile even if callbacks
            // retire while recording continues.
            frame_submissions: cost.objects,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum DomainError {
    #[error("prepared resource arithmetic overflow")]
    Overflow,
    #[error("prepared IR quota exhausted: requested {requested:?}, used {used:?}")]
    Budget {
        requested: PreparedCost,
        used: PreparedCost,
        limit: PreparedCost,
    },
    #[error("prepared resources are still held by submitted GPU work")]
    Backpressure,
    #[error("frame submission work limit exhausted ({limit})")]
    FrameSubmissionBudget { limit: usize },
    #[error("a managed frame scope is already active on this device domain")]
    FrameAlreadyActive,
    #[error("prepared submission belongs to another device domain")]
    ForeignOwner,
    #[error("device domain is lost")]
    Lost,
    #[error("prepared submission quota exhausted")]
    SubmissionBudget,
    #[error("another device domain took this device's error handler")]
    ErrorHandlerReplaced,
}

#[derive(Debug)]
struct LedgerState {
    used: PreparedCost,
    submissions: usize,
    retirements: usize,
    /// The device is lost: the domain admits no preparation, frame or submission.
    lost: bool,
    frame: Option<(u64, usize, usize)>,
    /// What the open frame reserved and still holds: a request that does not
    /// fit beside it never fits while that frame asks.
    frame_held: PreparedCost,
    next_frame: u64,
    /// The last submission admitted.
    submitted: SubmissionSerial,
    /// The highest submission whose work the queue reported done.
    completed: SubmissionSerial,
}

#[derive(Debug)]
struct Ledger {
    limits: PreparedIrLimits,
    state: CrossThreadMutex<LedgerState>,
}

impl Ledger {
    fn new(limits: PreparedIrLimits) -> Arc<Self> {
        Arc::new(Self {
            limits,
            state: CrossThreadMutex::new(LedgerState {
                used: PreparedCost::default(),
                submissions: 0,
                retirements: 0,
                lost: false,
                frame: None,
                frame_held: PreparedCost::default(),
                next_frame: 0,
                submitted: SubmissionSerial::default(),
                completed: SubmissionSerial::default(),
            }),
        })
    }

    // All operations under this lock are primitive arithmetic, with no user code.
    // The lock does not poison, so a reservation's Drop takes it during containment too.
    fn state(&self) -> CrossThreadMutexGuard<'_, LedgerState> {
        self.state.lock()
    }

    fn reserve(self: &Arc<Self>, cost: PreparedCost) -> Result<PreparedPermit, DomainError> {
        let mut state = self.state();
        if state.lost {
            return Err(DomainError::Lost);
        }
        let next = state.used.checked_add(cost).ok_or(DomainError::Overflow)?;
        let frame_next = state
            .frame_held
            .checked_add(cost)
            .ok_or(DomainError::Overflow)?;
        if !next.fits(self.limits.cost) {
            let current = state.frame.map_or(0, |(_, _, live)| live);
            // What the open frame holds does not leave while the frame asks:
            // a request that does not fit beside it never fits, however much
            // earlier work retires, so it is refused for good, not held back.
            if frame_next.fits(self.limits.cost)
                && (state.submissions > current || state.retirements > 0)
            {
                return Err(DomainError::Backpressure);
            }
            return Err(DomainError::Budget {
                requested: cost,
                used: state.used,
                limit: self.limits.cost,
            });
        }
        state.used = next;
        let frame = state.frame.map(|(id, _, _)| id);
        if frame.is_some() {
            state.frame_held = frame_next;
        }
        drop(state);
        Ok(PreparedPermit {
            ledger: Arc::clone(self),
            cost,
            frame,
        })
    }

    fn submission(self: &Arc<Self>) -> Result<SubmissionPermit, DomainError> {
        let mut state = self.state();
        if state.lost {
            return Err(DomainError::Lost);
        }
        if state
            .frame
            .is_some_and(|(_, count, _)| count >= self.limits.frame_submissions)
        {
            return Err(DomainError::FrameSubmissionBudget {
                limit: self.limits.frame_submissions,
            });
        }
        if state.frame.is_none() && state.submissions >= self.limits.submissions {
            return Err(DomainError::SubmissionBudget);
        }
        let serial = SubmissionSerial(
            state
                .submitted
                .0
                .checked_add(1)
                .ok_or(DomainError::Overflow)?,
        );
        state.submitted = serial;
        state.submissions += 1;
        let frame = state.frame.map(|(id, _, _)| id);
        if let Some((_, count, live)) = state.frame.as_mut() {
            *count += 1;
            *live += 1;
        }
        drop(state);
        Ok(SubmissionPermit {
            ledger: Arc::clone(self),
            frame,
            serial,
        })
    }

    fn retirement(self: &Arc<Self>) -> Result<RetirementPermit, DomainError> {
        let mut state = self.state();
        state.retirements = state
            .retirements
            .checked_add(1)
            .ok_or(DomainError::Overflow)?;
        drop(state);
        Ok(RetirementPermit(Arc::clone(self)))
    }

    /// Why a frame could not begin now, or `None` when one could.
    fn frame_refusal(&self, state: &LedgerState) -> Option<DomainError> {
        if state.lost {
            return Some(DomainError::Lost);
        }
        if state.frame.is_some() {
            return Some(DomainError::FrameAlreadyActive);
        }
        (state.submissions >= self.limits.submissions).then_some(DomainError::SubmissionBudget)
    }

    fn admits_frame(&self) -> Result<(), DomainError> {
        self.frame_refusal(&self.state()).map_or(Ok(()), Err)
    }

    fn begin_frame(self: &Arc<Self>) -> Result<FrameSubmissionScope, DomainError> {
        let mut state = self.state();
        if let Some(refusal) = self.frame_refusal(&state) {
            return Err(refusal);
        }
        let id = state
            .next_frame
            .checked_add(1)
            .ok_or(DomainError::Overflow)?;
        state.next_frame = id;
        state.frame = Some((id, 0, 0));
        drop(state);
        Ok(FrameSubmissionScope {
            ledger: Arc::clone(self),
            id,
            errors: None,
        })
    }
}

/// Outer managed frame work bound; child painter resets never reset this count.
/// It holds the frame's error window ([`DeviceDomain::begin_frame_scope`]),
/// which closes with it on every exit.
#[derive(Debug)]
pub(crate) struct FrameSubmissionScope {
    ledger: Arc<Ledger>,
    id: u64,
    errors: Option<ErrorWindow>,
}

impl FrameSubmissionScope {
    /// Closes the frame's error window and answers the first GPU error the
    /// frame's thread raised while it was open (ADR-0460 §1): read after the
    /// frame's last submit and before it commits anything. A second call
    /// answers `None`.
    pub(crate) fn fault(&mut self) -> Option<CapturedFault> {
        self.errors.take()?.close()
    }
}

impl Drop for FrameSubmissionScope {
    fn drop(&mut self) {
        let mut state = self.ledger.state();
        if state.frame.is_some_and(|(id, _, _)| id == self.id) {
            state.frame = None;
            state.frame_held = PreparedCost::default();
        }
    }
}

/// Non-cloneable charge, retained until discard or submitted GPU completion.
#[derive(Debug)]
pub(crate) struct PreparedPermit {
    ledger: Arc<Ledger>,
    cost: PreparedCost,
    /// The frame that reserved it while that frame was open, whose held
    /// charge it counts in.
    frame: Option<u64>,
}

impl Drop for PreparedPermit {
    fn drop(&mut self) {
        let mut state = self.ledger.state();
        state.used = state.used.saturating_sub(self.cost);
        if let Some(frame) = self.frame
            && state.frame.is_some_and(|(id, _, _)| id == frame)
        {
            state.frame_held = state.frame_held.saturating_sub(self.cost);
        }
    }
}

#[derive(Debug)]
struct SubmissionPermit {
    ledger: Arc<Ledger>,
    frame: Option<u64>,
    serial: SubmissionSerial,
}

impl Drop for SubmissionPermit {
    /// Runs when the queue reports the submission's work done (the hold
    /// completes), or with a quarantined hold at the domain's teardown.
    fn drop(&mut self) {
        let mut state = self.ledger.state();
        state.submissions = state.submissions.saturating_sub(1);
        state.completed = state.completed.max(self.serial);
        if let Some((id, _, live)) = state.frame.as_mut()
            && Some(*id) == self.frame
        {
            *live = live.saturating_sub(1);
        }
    }
}

#[derive(Debug)]
struct RetirementPermit(Arc<Ledger>);

impl Drop for RetirementPermit {
    fn drop(&mut self) {
        let mut state = self.0.state();
        state.retirements = state.retirements.saturating_sub(1);
    }
}

/// A submission's command buffers in the order the GPU runs them; four inline,
/// the most a frame with one prepared 3D scene records (ADR-0432).
pub(crate) type SubmissionBuffers = smallvec::SmallVec<[wgpu::CommandBuffer; 4]>;
pub(crate) type SubmissionPermits = smallvec::SmallVec<[Arc<PreparedPermit>; 4]>;

impl From<DomainError> for Error {
    fn from(error: DomainError) -> Self {
        match error {
            DomainError::Overflow => Self::PreparedResourceOverflow,
            DomainError::Budget {
                requested,
                used,
                limit,
            } => Self::PreparedResourceLimit {
                resource: "prepared objects",
                requested: requested.objects.saturating_add(used.objects),
                limit: limit.objects,
            },
            DomainError::ForeignOwner => Self::DeviceDomainMismatch,
            DomainError::FrameSubmissionBudget { limit } => Self::PreparedResourceLimit {
                resource: "frame submissions",
                requested: limit.saturating_add(1),
                limit,
            },
            DomainError::Lost => Self::DeviceLost,
            DomainError::FrameAlreadyActive => Self::FrameAlreadyActive,
            DomainError::SubmissionBudget | DomainError::Backpressure => Self::GpuBackpressure,
            DomainError::ErrorHandlerReplaced => Self::GpuErrorHandlerReplaced,
        }
    }
}

#[derive(Debug)]
struct CompletionPayload {
    _permits: SubmissionPermits,
    _external_leases: Vec<SubmittedKeepAlive>,
    _submission: Option<SubmissionPermit>,
    _metadata: Option<Arc<PreparedPermit>>,
    _retirement: Option<RetirementPermit>,
}

#[derive(Debug)]
struct CompletionHold {
    state: CrossThreadMutex<(bool, bool, Option<CompletionPayload>)>,
}

impl CompletionHold {
    fn new(
        permits: SubmissionPermits,
        submission: Option<SubmissionPermit>,
        metadata: Option<Arc<PreparedPermit>>,
        retirement: Option<RetirementPermit>,
        external_leases: Vec<SubmittedKeepAlive>,
    ) -> Arc<Self> {
        Arc::new(Self {
            state: CrossThreadMutex::new((
                true,
                false,
                Some(CompletionPayload {
                    _permits: permits,
                    _external_leases: external_leases,
                    _submission: submission,
                    _metadata: metadata,
                    _retirement: retirement,
                }),
            )),
        })
    }

    fn arm(&self) {
        let payload = {
            let mut state = self.state.lock();
            state.0 = false;
            if state.1 { state.2.take() } else { None }
        };
        drop(payload);
    }

    fn complete(&self) {
        let payload = {
            let mut state = self.state.lock();
            state.1 = true;
            if state.0 { None } else { state.2.take() }
        };
        drop(payload);
    }
}

/// Marks `ledger` lost and keeps `hold` until the owner's teardown, then opens the `gate`.
fn quarantine(
    ledger: &Ledger,
    mut gate: CrossThreadMutexGuard<'_, Vec<Arc<CompletionHold>>>,
    hold: Arc<CompletionHold>,
) {
    ledger.state().lost = true;
    gate.push(hold);
}

/// Shared production/private-failure seam. Submit panic may follow partial GPU
/// acceptance, so no callback is taken as proof for that failed invocation.
fn submit_and_track<T>(
    ledger: &Arc<Ledger>,
    gate: &CrossThreadMutex<Vec<Arc<CompletionHold>>>,
    permits: SubmissionPermits,
    metadata: Option<Arc<PreparedPermit>>,
    external_leases: Vec<SubmittedKeepAlive>,
    submit: impl FnOnce() -> T,
    register: impl FnOnce(Arc<CompletionHold>),
) -> Result<T, DomainError> {
    let gate = gate.lock();
    let submitted = ledger.submission()?;
    let hold = CompletionHold::new(permits, Some(submitted), metadata, None, external_leases);
    let submitted = catch(submit);
    let registered = catch(|| register(Arc::clone(&hold)));
    // The ledger is lost and the gate open before a payload is destroyed, a panic's or the
    // submission's own: a destructor may ask either.
    if submitted.is_err() || registered.is_err() {
        quarantine(ledger, gate, hold);
    } else {
        drop(gate);
        hold.arm();
    }
    let first = match (submitted, registered) {
        (Ok(value), Ok(())) => return Ok(value),
        (Err(first), _) | (Ok(_), Err(first)) => first,
    };
    FirstPanic::from(first).resume();
    // The thread unwinds already, and that panic goes on: the submission is refused.
    Err(DomainError::Lost)
}

/// Consuming submission bundle: fields cannot be detached or submitted twice.
#[derive(Debug)]
pub(crate) struct PreparedSubmission {
    ledger: Arc<Ledger>,
    buffers: SubmissionBuffers,
    permits: SubmissionPermits,
    external_leases: Vec<SubmittedKeepAlive>,
}

/// Shared by managed painters for one device generation, never process-global.
#[derive(Debug)]
pub(crate) struct DeviceDomain {
    id: NonZeroU64,
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    ledger: Arc<Ledger>,
    /// Serializes a submit with the registration of its callback, whose API targets the previous
    /// submit, and holds what a failed one leaves: its GPU work may still run.
    ///
    /// Owner teardown drops this bookkeeping, not a claim of GPU or driver completion. Imported
    /// allocations carry only a weak owner; completion holds must not form a cycle of domain,
    /// queue and callback.
    submit_gate: CrossThreadMutex<Vec<Arc<CompletionHold>>>,
    /// The device's uncaptured errors, each frame's first kept while its
    /// window is open (ADR-0460 §1). The device's handler holds it, not the
    /// domain, so the handler forms no cycle with the domain.
    errors: Arc<FrameErrors>,
    /// What the errors and the loss of an application's device come through;
    /// `None` where the device's handlers are the engine's.
    watch: Option<DeviceWatch>,
    /// The layouts, shader modules and pipelines created on this device, for its warm-up and every
    /// painter alike.
    pipeline_table: PipelineTable,
    /// Whether frames on this device push the three WebGPU error scopes
    /// (`BrowserWebGpu`, ADR-0460 §1).
    uses_error_scopes: bool,
    /// Forces error scopes on a non-WebGPU test device so native CI exercises
    /// the deferred error-scope pipeline over real wgpu errors.
    #[cfg(all(test, feature = "testing", not(target_arch = "wasm32")))]
    force_error_scopes: std::sync::atomic::AtomicBool,
}

impl DeviceDomain {
    pub(crate) fn new(device: Arc<wgpu::Device>, queue: Arc<wgpu::Queue>) -> Arc<Self> {
        Self::with_limits(device, queue, PreparedIrLimits::default())
    }

    pub(crate) fn with_limits(
        device: Arc<wgpu::Device>,
        queue: Arc<wgpu::Queue>,
        limits: PreparedIrLimits,
    ) -> Arc<Self> {
        let errors = FrameErrors::install(&device);
        Self::with_errors(device, queue, limits, errors, None)
    }

    /// The domain of a device an application lent: its errors and its loss
    /// come through `watch`, and no handler of the device is touched
    /// (ADR-0554 §6).
    pub(crate) fn on_host_device(
        device: Arc<wgpu::Device>,
        queue: Arc<wgpu::Queue>,
        watch: DeviceWatch,
    ) -> Arc<Self> {
        let errors = FrameErrors::unattached(&device);
        Self::with_errors(
            device,
            queue,
            PreparedIrLimits::default(),
            errors,
            Some(watch),
        )
    }

    /// Another domain on `domain`'s device and queue, with a ledger of its
    /// own under `limits`, whose frames read `domain`'s error record: wgpu
    /// keeps one error handler a device, which a record of its own would take
    /// from `domain` ([`FrameErrors::install`]).
    #[cfg(test)]
    pub(crate) fn sharing_errors(domain: &Self, limits: PreparedIrLimits) -> Arc<Self> {
        Self::with_errors(
            Arc::clone(&domain.device),
            Arc::clone(&domain.queue),
            limits,
            Arc::clone(&domain.errors),
            None,
        )
    }

    fn with_errors(
        device: Arc<wgpu::Device>,
        queue: Arc<wgpu::Queue>,
        limits: PreparedIrLimits,
        errors: Arc<FrameErrors>,
        watch: Option<DeviceWatch>,
    ) -> Arc<Self> {
        let uses_error_scopes = device.adapter_info().backend == wgpu::Backend::BrowserWebGpu;
        Arc::new(Self {
            id: DEVICE_DOMAIN_IDS
                .next()
                .expect("BUG: u64 device domain identity space exhausted"),
            device,
            queue,
            ledger: Ledger::new(limits),
            submit_gate: CrossThreadMutex::new(Vec::new()),
            errors,
            watch,
            pipeline_table: PipelineTable::default(),
            uses_error_scopes,
            #[cfg(all(test, feature = "testing", not(target_arch = "wasm32")))]
            force_error_scopes: std::sync::atomic::AtomicBool::new(false),
        })
    }

    /// What this domain hears an application's device through; `None` for a
    /// device of the engine's own.
    pub(crate) fn watch(&self) -> Option<&DeviceWatch> {
        self.watch.as_ref()
    }

    /// The call of the engine that starts on this thread: until the answer
    /// drops, an error raised here on an application's device is the engine's
    /// ([`DeviceWatch::takes`]). Every entry of a context that creates,
    /// writes or submits on the device holds one.
    pub(crate) fn enter(&self) -> EngineCall {
        self.watch
            .as_ref()
            .filter(|_| !self.uses_error_scopes)
            .map_or_else(EngineCall::unmarked, |watch| {
                EngineCaller::new(watch.clone(), Arc::clone(&self.errors)).enter()
            })
    }

    /// Whether another handler took the place of the one that hears this
    /// domain's errors.
    fn hears_nothing(&self) -> bool {
        self.errors.displaced() || self.watch.as_ref().is_some_and(DeviceWatch::is_displaced)
    }

    /// Whether the device of an application is lost, asked of the device
    /// where neither of its handlers said so (ADR-0554 §6): it refuses an
    /// empty submission, which a device that is there takes. The loss is then
    /// every context's on the device. `false` on a device of the engine's
    /// own, whose callback tells, and in a browser, which numbers no
    /// submission. A domain closed by a panic inside a submission
    /// ([`Self::is_lost`]) says nothing of the device, which is asked.
    pub(crate) fn finds_a_loss(&self) -> bool {
        let Some(watch) = &self.watch else {
            return false;
        };
        if !watch.is_lost() {
            if self.uses_error_scopes || self.queue.submit(std::iter::empty()).is_some() {
                return false;
            }
            watch.lost();
        }
        self.mark_lost();
        true
    }

    /// Whether managed slot frames on this domain push the three WebGPU error
    /// scopes (ADR-0460 §1).
    pub(crate) fn uses_error_scopes(&self) -> bool {
        #[cfg(all(test, feature = "testing", not(target_arch = "wasm32")))]
        if self
            .force_error_scopes
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return true;
        }
        self.uses_error_scopes
    }

    #[cfg(all(test, feature = "testing", not(target_arch = "wasm32")))]
    pub(crate) fn set_force_error_scopes(&self, enabled: bool) {
        self.force_error_scopes
            .store(enabled, std::sync::atomic::Ordering::Release);
    }

    /// The process-unique identity of this device domain.
    pub(crate) fn id(&self) -> u64 {
        self.id.get()
    }

    /// The record of the device's errors, whose handler this domain
    /// installed when it was made.
    pub(crate) fn frame_errors(&self) -> &Arc<FrameErrors> {
        &self.errors
    }

    pub(crate) fn pipeline_table(&self) -> &PipelineTable {
        &self.pipeline_table
    }

    pub(crate) fn device(&self) -> &Arc<wgpu::Device> {
        &self.device
    }

    pub(crate) fn queue(&self) -> &Arc<wgpu::Queue> {
        &self.queue
    }

    /// Opens a frame: its submissions count against the frame's budget, and
    /// its error window is open on the calling thread until the scope's
    /// [`fault`](FrameSubmissionScope::fault) is read or the scope drops.
    ///
    /// A domain whose error record another took the device's handler from
    /// opens no frame ([`DomainError::ErrorHandlerReplaced`]): its window
    /// would see none of the frame's errors.
    pub(crate) fn begin_frame_scope(&self) -> Result<FrameSubmissionScope, DomainError> {
        if self.hears_nothing() {
            return Err(DomainError::ErrorHandlerReplaced);
        }
        self.poll();
        let mut scope = {
            let _gate = self.submit_gate.lock();
            self.ledger.begin_frame()?
        };
        scope.errors = Some(self.errors.open_frame());
        Ok(scope)
    }

    /// Whether [`Self::begin_frame_scope`] would open a frame now, without
    /// opening one: for a frame whose scope opens later, inside a step that
    /// must not run on a frame the ledger refuses.
    pub(crate) fn admits_frame(&self) -> Result<(), DomainError> {
        self.poll();
        let _gate = self.submit_gate.lock();
        self.ledger.admits_frame()
    }

    pub(crate) fn reserve(&self, cost: PreparedCost) -> Result<Arc<PreparedPermit>, DomainError> {
        self.ledger.reserve(cost).map(Arc::new)
    }

    /// The last submission the domain admitted: an object retired now waits
    /// for it, since every earlier use of the object was submitted by then.
    pub(crate) fn last_submission(&self) -> SubmissionSerial {
        self.ledger.state().submitted
    }

    /// The highest submission whose work the queue reported done.
    pub(crate) fn completed_submission(&self) -> SubmissionSerial {
        self.ledger.state().completed
    }

    pub(crate) fn prepare(
        &self,
        buffers: impl Into<SubmissionBuffers>,
        permits: impl Into<SubmissionPermits>,
    ) -> Result<PreparedSubmission, DomainError> {
        self.prepare_with_external_leases(buffers, permits, Vec::new())
    }

    pub(crate) fn prepare_with_external_leases(
        &self,
        buffers: impl Into<SubmissionBuffers>,
        permits: impl Into<SubmissionPermits>,
        external_leases: Vec<SubmittedKeepAlive>,
    ) -> Result<PreparedSubmission, DomainError> {
        let buffers: SubmissionBuffers = buffers.into();
        let permits: SubmissionPermits = permits.into();
        if external_leases
            .iter()
            .any(|lease| !lease.is_for_domain(self))
        {
            return Err(DomainError::ForeignOwner);
        }
        if permits
            .iter()
            .any(|permit| !Arc::ptr_eq(&permit.ledger, &self.ledger))
        {
            return Err(DomainError::ForeignOwner);
        }
        Ok(PreparedSubmission {
            ledger: Arc::clone(&self.ledger),
            buffers,
            permits,
            external_leases,
        })
    }

    /// Submits `prepared` and tracks its completion. The index is `None` where
    /// wgpu gives none: every submission on WebGPU, and on a native backend a
    /// submission that did not start (wgpu reports why through the device's
    /// error handler).
    pub(crate) fn submit(
        &self,
        prepared: PreparedSubmission,
    ) -> Result<Option<wgpu::SubmissionIndex>, DomainError> {
        if !Arc::ptr_eq(&prepared.ledger, &self.ledger) {
            return Err(DomainError::ForeignOwner);
        }
        // Progress must precede admission and stay outside submit_gate: a full
        // prior backlog must be able to retire on scheduled native retries.
        self.poll();
        // The submission's completion metadata is one prepared object.
        let metadata = self
            .ledger
            .reserve(PreparedCost::objects(1))
            .map(Arc::new)?;
        let index = submit_and_track(
            &self.ledger,
            &self.submit_gate,
            prepared.permits,
            Some(metadata),
            prepared.external_leases,
            || self.queue.submit(prepared.buffers),
            |hold| self.queue.on_submitted_work_done(move || hold.complete()),
        )?;
        if index.is_none() && !self.uses_error_scopes && self.watch.is_some() {
            if self.finds_a_loss() {
                return Err(DomainError::Lost);
            }
            // A device that is there found the work invalid.
            self.errors.note_refused_submission();
        }
        Ok(index)
    }

    /// Native nonblocking progress: runs the callbacks of finished work. On
    /// WebGPU the browser supplies progress and the call does nothing.
    pub(crate) fn poll(&self) {
        // wgpu 31 returns a `PollError` only to a wait: its native backend makes
        // one of `Timeout` and `WrongSubmissionIndex` and panics on a device
        // error (`handle_error_fatal`), and WebGPU answers `CantWait` to `Wait`.
        let polled = self.device.poll(wgpu::PollType::Poll);
        debug_assert!(polled.is_ok(), "BUG: a nonblocking poll failed: {polled:?}");
    }

    pub(crate) fn is_lost(&self) -> bool {
        self.ledger.state().lost
    }

    /// Rejects submission without releasing outstanding completion-owned charges.
    ///
    /// Does not acquire `submit_gate`: wgpu can invoke `device_lost_callback`
    /// synchronously from inside `Queue::submit` or `on_submitted_work_done`
    /// while the calling thread already holds `submit_gate`.
    pub(crate) fn mark_lost(&self) {
        self.ledger.state().lost = true;
    }

    /// Conservatively retains live allocation charges through all earlier work.
    /// Used by persistent target Drop, including discarded candidates. This is
    /// accounting retirement, not a promise that driver memory is released.
    pub(crate) fn retire_after_previous_submissions(&self, permits: impl Into<SubmissionPermits>) {
        self.retire_resources_after_previous_submissions(permits, Vec::new());
    }

    /// Trusted raw submissions retain captured allocations as well as charges.
    pub(crate) fn retire_resources_after_previous_submissions(
        &self,
        permits: impl Into<SubmissionPermits>,
        external_leases: Vec<SubmittedKeepAlive>,
    ) {
        let permits: SubmissionPermits = permits.into();
        if permits.is_empty() && external_leases.is_empty() {
            return;
        }
        let gate = self.submit_gate.lock();
        let retirement = if let Ok(retirement) = self.ledger.retirement() {
            Some(retirement)
        } else {
            self.ledger.state().lost = true;
            None
        };
        let hold = CompletionHold::new(permits, None, None, retirement, external_leases);
        let callback = Arc::clone(&hold);
        let registered = catch(|| {
            self.queue
                .on_submitted_work_done(move || callback.complete());
        });
        // This method runs from an allocation's `Drop`: it never starts a second unwind, and the
        // caught panic is destroyed under containment, once the gate is open.
        if registered.is_err() {
            quarantine(&self.ledger, gate, hold);
        } else {
            drop(gate);
            hold.arm();
        }
    }
}

// A final poll can invoke trusted embedder callbacks. Drop must not start a
// second unwind; the payload is destroyed under containment (ADR-0281).
fn contain_final_progress(progress: impl FnOnce()) {
    drop(catch(progress));
}

impl Drop for DeviceDomain {
    fn drop(&mut self) {
        // A final nonblocking progress opportunity. Dropping the owner does not
        // claim GPU completion; raw device clones remain the embedder's obligation.
        contain_final_progress(|| {
            self.poll();
        });
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    /// A lost domain admits no preparation, frame or submission, and the
    /// engine's error says the device is lost.
    #[test]
    fn a_lost_domain_refuses_everything_as_lost() {
        let limits = PreparedIrLimits {
            cost: PreparedCost::objects(4),
            submissions: 4,
            frame_submissions: 4,
        };
        let cost = PreparedCost::objects(1);
        let ledger = Ledger::new(limits);
        ledger.state().lost = true;
        assert!(matches!(ledger.reserve(cost), Err(DomainError::Lost)));
        assert!(matches!(ledger.admits_frame(), Err(DomainError::Lost)));
        assert!(matches!(ledger.submission(), Err(DomainError::Lost)));
        let lost = ledger
            .begin_frame()
            .expect_err("a lost domain opens no frame");
        assert!(matches!(Error::from(lost), Error::DeviceLost));
    }

    #[test]
    fn prepared_quota_failure_and_retirement() {
        let limits = PreparedIrLimits {
            cost: PreparedCost::objects(1),
            submissions: 1,
            frame_submissions: 1,
        };
        let cost = PreparedCost::objects(1);
        let ledger = Ledger::new(limits);
        let first = ledger.reserve(cost).expect("initial admission");
        assert!(matches!(
            ledger.reserve(PreparedCost::objects(usize::MAX)),
            Err(DomainError::Overflow)
        ));
        assert!(matches!(
            ledger.reserve(cost),
            Err(DomainError::Budget { .. })
        ));
        let submitted = ledger.submission().expect("first submission");
        assert!(matches!(
            ledger.reserve(cost),
            Err(DomainError::Backpressure)
        ));
        assert!(matches!(
            ledger.submission(),
            Err(DomainError::SubmissionBudget)
        ));
        // A delayed callback owns these values; CPU frame finish releases nothing.
        let completion = move || {
            drop(first);
            drop(submitted);
        };
        assert_eq!(ledger.state().used, cost);
        completion();
        let next = ledger.reserve(cost).expect("capacity after completion");
        drop(next);
        assert_eq!(ledger.state().used, PreparedCost::default());
        let overflow = ledger.reserve(PreparedCost::objects(usize::MAX));
        assert!(matches!(overflow, Err(DomainError::Budget { .. })));
        let kept = ledger.reserve(cost).expect("next valid operation");
        ledger.state().lost = true;
        assert!(matches!(ledger.submission(), Err(DomainError::Lost)));
        assert_eq!(ledger.state().used, cost);
        drop(kept);
        assert_eq!(ledger.state().used, PreparedCost::default());
        #[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
        real_gpu_completion_releases_charge();
        competing_submit_faults_keep_charges();
        a_submission_that_fails_in_an_unwind_is_refused();
        a_losing_panic_is_destroyed_after_the_ledger_is_lost();
        bounded_frame_work_is_not_transient_backpressure();
        active_frame_work_is_separate_from_prior_backlog();
        delayed_allocation_retirement_keeps_retry_durable();
        current_frame_resource_shortage_is_hard();
        a_request_the_open_frame_cannot_hold_is_refused_for_good();
        registration_completion_races();
        contain_final_progress(|| panic!("final progress fault"));
    }

    fn delayed_allocation_retirement_keeps_retry_durable() {
        let cost = PreparedCost::objects(1);
        let ledger = Ledger::new(PreparedIrLimits {
            cost,
            ..Default::default()
        });
        let allocation = Arc::new(ledger.reserve(cost).expect("old spare allocation"));
        let retirement = ledger.retirement().expect("nonempty allocation retirement");
        let hold = CompletionHold::new(
            smallvec::smallvec![allocation],
            None,
            None,
            Some(retirement),
            Vec::new(),
        );
        hold.arm();
        let frame = ledger
            .begin_frame()
            .expect("resize frame has no GPU backlog");
        assert_eq!(ledger.state().submissions, 0);
        assert!(matches!(
            ledger.reserve(cost),
            Err(DomainError::Backpressure)
        ));
        // An intrinsically too-large reservation still fails hard, irrespective
        // of pending retirement.
        assert!(matches!(
            ledger.reserve(PreparedCost::objects(2)),
            Err(DomainError::Budget { .. })
        ));
        hold.complete();
        hold.complete();
        assert_eq!(ledger.state().retirements, 0);
        drop(
            ledger
                .reserve(cost)
                .expect("next allocation after browser callback"),
        );
        drop(frame);
    }

    fn active_frame_work_is_separate_from_prior_backlog() {
        let ledger = Ledger::new(PreparedIrLimits {
            frame_submissions: 128,
            ..Default::default()
        });
        let frame = ledger.begin_frame().expect("first scene frame");
        let mut pending = Vec::new();
        // No callbacks run: models synchronous browser execution, not native
        // polling which can conceal the old fixed in-flight window failure.
        for _ in 0..100 {
            pending.push(
                ledger
                    .submission()
                    .expect("active frame exceeds prior backlog window"),
            );
        }
        drop(frame);
        assert!(matches!(
            ledger.begin_frame(),
            Err(DomainError::SubmissionBudget)
        ));
        drop(pending);
        let next = ledger
            .begin_frame()
            .expect("retired backlog permits next scene");
        drop(ledger.submission().expect("next scene work"));
        drop(next);
    }

    /// A request that does not fit beside what the open frame already holds is
    /// refused for good (`Budget`), even while earlier work is in flight: that
    /// work retiring cannot make room the frame itself takes, so `Backpressure`
    /// would have the caller retry a request that never fits. One that fits
    /// beside the frame's own charge is held back while earlier work is in
    /// flight, and admitted once it retires.
    ///
    /// Red-check: test `cost` instead of the frame's held charge plus `cost`
    /// in `Ledger::reserve` and the too-large request answers `Backpressure`.
    /// ```diff
    /// src/device/domain.rs
    /// -            if frame_next.fits(self.limits.cost)
    /// +            if cost.fits(self.limits.cost)
    /// ```
    fn a_request_the_open_frame_cannot_hold_is_refused_for_good() {
        let unit = PreparedCost::objects(1);
        let ledger = Ledger::new(PreparedIrLimits {
            cost: PreparedCost::objects(3),
            submissions: 4,
            frame_submissions: 4,
        });
        let earlier = ledger.reserve(unit).expect("the earlier frame's charge");
        let in_flight = ledger.submission().expect("the earlier frame's work");
        let frame = ledger.begin_frame().expect("the next frame");
        let held = ledger.reserve(unit).expect("the frame's first charge");
        let double = PreparedCost::objects(2);
        let triple = PreparedCost::objects(3);
        assert!(
            matches!(ledger.reserve(double), Err(DomainError::Backpressure)),
            "room the earlier work holds comes back when it retires"
        );
        assert!(
            matches!(ledger.reserve(triple), Err(DomainError::Budget { .. })),
            "the frame's own charge leaves no room for it, whatever retires"
        );
        drop(in_flight);
        drop(earlier);
        let admitted = ledger
            .reserve(double)
            .expect("room once the earlier work retired");
        drop(admitted);
        assert!(
            matches!(ledger.reserve(triple), Err(DomainError::Budget { .. })),
            "still refused with nothing in flight"
        );
        drop(held);
        assert_eq!(ledger.state().frame_held, PreparedCost::default());
        drop(frame);
    }

    fn current_frame_resource_shortage_is_hard() {
        let cost = PreparedCost::objects(1);
        let ledger = Ledger::new(PreparedIrLimits {
            cost,
            submissions: 4,
            frame_submissions: 4,
        });
        let permit = ledger.reserve(cost).expect("initial allocation");
        let previous = ledger.submission().expect("previous frame work");
        let frame = ledger.begin_frame().expect("next frame");
        let current = ledger.submission().expect("current frame work");
        assert!(matches!(
            ledger.reserve(cost),
            Err(DomainError::Backpressure)
        ));
        drop(previous);
        assert!(matches!(
            ledger.reserve(cost),
            Err(DomainError::Budget { .. })
        ));
        drop(current);
        drop(permit);
        let next = ledger.reserve(cost).expect("next admitted operation");
        drop(next);
        drop(frame);
    }

    fn registration_completion_races() {
        for fail in [false, true] {
            let cost = PreparedCost::objects(1);
            let ledger = Ledger::new(PreparedIrLimits {
                cost,
                submissions: 1,
                frame_submissions: 1,
            });
            let holds = CrossThreadMutex::new(Vec::new());
            let permit = Arc::new(ledger.reserve(cost).expect("initial charge"));
            let outcome = flui_foundation::panic::catch(|| {
                submit_and_track(
                    &ledger,
                    &holds,
                    smallvec::smallvec![permit],
                    None,
                    Vec::new(),
                    || (),
                    |hold| {
                        hold.complete();
                        assert_eq!(
                            ledger.state().used,
                            cost,
                            "not armed before registration returns"
                        );
                        assert!(!fail, "registration fault");
                    },
                )
                .expect("submission admitted");
            });
            assert_eq!(outcome.is_err(), fail);
            assert_eq!(
                ledger.state().used,
                if fail { cost } else { PreparedCost::default() }
            );
            if fail {
                assert!(matches!(ledger.reserve(cost), Err(DomainError::Lost)));
            }
        }
    }

    fn bounded_frame_work_is_not_transient_backpressure() {
        let ledger = Ledger::new(PreparedIrLimits {
            cost: PreparedCost::default(),
            submissions: 1,
            frame_submissions: 1,
        });
        let frame = ledger.begin_frame().expect("outer scope");
        assert!(matches!(
            ledger.begin_frame(),
            Err(DomainError::FrameAlreadyActive)
        ));
        drop(ledger.submission().expect("first frame submission"));
        // Even after GPU work retired, repeating this oversized frame is hard.
        assert!(matches!(
            ledger.submission(),
            Err(DomainError::FrameSubmissionBudget { limit: 1 })
        ));
        drop(frame);
        let next = ledger.begin_frame().expect("next bounded frame");
        drop(ledger.submission().expect("next frame progresses"));
        drop(next);
    }

    /// A submission that fails while the thread already unwinds keeps its charge and is refused:
    /// the first panic goes on, and a second one would abort.
    fn a_submission_that_fails_in_an_unwind_is_refused() {
        struct SubmitsOnDrop<'a> {
            ledger: &'a Arc<Ledger>,
            submit_fails: bool,
            refused: &'a Cell<Option<DomainError>>,
        }
        impl Drop for SubmitsOnDrop<'_> {
            fn drop(&mut self) {
                let permit = Arc::new(self.ledger.reserve(PreparedCost::objects(1)).expect("room"));
                let holds = CrossThreadMutex::new(Vec::new());
                let submitted = submit_and_track(
                    self.ledger,
                    &holds,
                    smallvec::smallvec![permit],
                    None,
                    Vec::new(),
                    || assert!(!self.submit_fails, "submit fault"),
                    |_| assert!(self.submit_fails, "registration fault"),
                );
                self.refused.set(submitted.err());
            }
        }
        for submit_fails in [true, false] {
            let cost = PreparedCost::objects(1);
            let ledger = Ledger::new(PreparedIrLimits {
                cost,
                submissions: 1,
                frame_submissions: 1,
            });
            let refused = Cell::new(None);
            let outcome = flui_foundation::panic::catch(|| {
                let _owner = SubmitsOnDrop {
                    ledger: &ledger,
                    submit_fails,
                    refused: &refused,
                };
                panic!("the first fault");
            });
            let first = outcome.expect_err("the frame unwinds");
            assert_eq!(
                first.payload().downcast_ref::<&str>().copied(),
                Some("the first fault")
            );
            assert!(matches!(refused.take(), Some(DomainError::Lost)));
            assert!(matches!(ledger.reserve(cost), Err(DomainError::Lost)));
        }
    }

    /// The panic that loses is destroyed once the ledger is lost and the gate open, so its
    /// payload's destructor gets an answer from both.
    fn a_losing_panic_is_destroyed_after_the_ledger_is_lost() {
        type Gate = CrossThreadMutex<Vec<Arc<CompletionHold>>>;
        struct AsksOnDrop(Arc<Ledger>, Arc<Gate>, Arc<CrossThreadMutex<Vec<bool>>>);
        impl Drop for AsksOnDrop {
            fn drop(&mut self) {
                let refused = self.0.reserve(PreparedCost::objects(1)).is_err();
                *self.2.lock() = vec![refused, self.1.try_lock().is_some()];
            }
        }
        let ledger = Ledger::new(PreparedIrLimits {
            cost: PreparedCost::objects(2),
            submissions: 1,
            frame_submissions: 1,
        });
        let gate = Arc::new(Gate::new(Vec::new()));
        let answers = Arc::new(CrossThreadMutex::new(Vec::new()));
        let payload = AsksOnDrop(Arc::clone(&ledger), Arc::clone(&gate), Arc::clone(&answers));
        let permit = Arc::new(ledger.reserve(PreparedCost::objects(1)).expect("room"));
        let outcome = flui_foundation::panic::catch(|| {
            submit_and_track(
                &ledger,
                &gate,
                smallvec::smallvec![permit],
                None,
                Vec::new(),
                || -> () { panic!("submit fault") },
                |_| std::panic::panic_any(payload),
            )
        });
        let first = outcome.expect_err("the submit's panic goes on");
        assert_eq!(
            first.payload().downcast_ref::<&str>().copied(),
            Some("submit fault")
        );
        assert_eq!(*answers.lock(), [true, true], "refused, and the gate open");
    }

    fn competing_submit_faults_keep_charges() {
        for (submit_fault, registration_fault) in [(true, false), (false, true), (true, true)] {
            let cost = PreparedCost::objects(1);
            let ledger = Ledger::new(PreparedIrLimits {
                cost,
                submissions: 1,
                frame_submissions: 1,
            });
            let holds = CrossThreadMutex::new(Vec::new());
            let permit = Arc::new(ledger.reserve(cost).expect("initial charge"));
            let mut callback = None;
            let outcome = flui_foundation::panic::catch(|| {
                submit_and_track(
                    &ledger,
                    &holds,
                    smallvec::smallvec![permit],
                    None,
                    Vec::new(),
                    || {
                        assert!(!submit_fault, "submit fault");
                    },
                    |hold| {
                        callback = Some(hold);
                        assert!(!registration_fault, "registration fault");
                    },
                )
                .expect("submission admitted");
            });
            let payload = outcome.expect_err("injected GPU boundary failure");
            let expected = if submit_fault {
                "submit fault"
            } else {
                "registration fault"
            };
            assert_eq!(
                payload.payload().downcast_ref::<&str>().copied(),
                Some(expected)
            );
            assert!(matches!(ledger.reserve(cost), Err(DomainError::Lost)));
            let callback = callback.expect("registration attempted even after submit panic");
            callback.complete();
            callback.complete();
            assert_eq!(
                ledger.state().used,
                cost,
                "uncertain GPU acceptance stays quarantined"
            );
            drop(callback);
            drop(holds);
            assert_eq!(ledger.state().used, PreparedCost::default());
            // Recovery is a fresh generation, not reopening the faulted owner.
            let recovered = Ledger::new(PreparedIrLimits {
                cost,
                submissions: 1,
                frame_submissions: 1,
            });
            let next = recovered
                .reserve(cost)
                .expect("recovered generation progresses");
            drop(next);
        }
    }

    #[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
    fn real_gpu_completion_releases_charge() {
        let (device, queue) =
            crate::tests::support::test_device_and_queue("Prepared quota retirement");
        let cost = PreparedCost::objects(1);
        let domain = DeviceDomain::with_limits(
            Arc::clone(&device),
            Arc::clone(&queue),
            PreparedIrLimits {
                cost: PreparedCost::objects(2),
                submissions: 1,
                frame_submissions: 1,
            },
        );
        let lease = test_external_lease(&domain);
        let probe = lease.lifetime_probe();
        let charge = domain.reserve(cost).expect("GPU allocation admitted");
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Retirement regression buffer"),
            size: 8,
            usage: wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        encoder.clear_buffer(&buffer, 0, None);
        let index = domain
            .submit(
                domain
                    .prepare_with_external_leases(
                        vec![encoder.finish()],
                        vec![charge],
                        vec![lease.into()],
                    )
                    .expect("prepared submission"),
            )
            .expect("GPU submission");
        assert!(
            probe.is_alive(),
            "CPU handoff must not release the captured allocation"
        );
        // Callback has not been pumped: only actual completion may release it.
        assert!(matches!(
            domain.reserve(PreparedCost::objects(1)),
            Err(DomainError::Backpressure)
        ));
        assert!(matches!(
            domain.reserve(cost),
            Err(DomainError::Backpressure)
        ));
        device
            .poll(wgpu::PollType::Wait {
                submission_index: index,
                timeout: Some(std::time::Duration::from_secs(10)),
            })
            .expect("bounded GPU completion progress");
        assert!(
            !probe.is_alive(),
            "completion releases the engine allocation lease"
        );
        assert_eq!(domain.ledger.state().submissions, 0);
        let next = domain
            .reserve(cost)
            .expect("next allocation after actual GPU callback");
        drop(next);
        assert_eq!(domain.ledger.state().used, PreparedCost::default());
        external_leases_survive_competing_faults(&device, &queue);
    }

    #[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
    fn test_external_lease(
        domain: &Arc<DeviceDomain>,
    ) -> crate::resources::external_textures::ExternalAllocationLease {
        use crate::resources::external_textures::{
            ExternalAlpha, ExternalColorEncoding, ExternalSampling, ExternalTextureDescriptor,
            ExternalTextureRegistry,
        };
        let texture = domain.device().create_texture(&wgpu::TextureDescriptor {
            label: Some("Completion-owned external allocation"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let mut registry = ExternalTextureRegistry::new(domain);
        let id = flui_painting::paint::TextureId::new(1);
        registry
            .register(
                id,
                texture,
                ExternalTextureDescriptor::new(
                    ExternalSampling::Nearest,
                    ExternalAlpha::Straight,
                    ExternalColorEncoding::EncodedSrgb,
                ),
            )
            .expect("validated allocation");
        registry
            .get(id)
            .expect("registered allocation")
            .lease()
            .clone()
    }

    #[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
    fn external_leases_survive_competing_faults(
        device: &Arc<wgpu::Device>,
        queue: &Arc<wgpu::Queue>,
    ) {
        for (submit_fault, registration_fault) in [(true, false), (false, true), (true, true)] {
            let domain = DeviceDomain::new(Arc::clone(device), Arc::clone(queue));
            let lease = test_external_lease(&domain);
            let probe = lease.lifetime_probe();
            let mut callback = None;
            let outcome = flui_foundation::panic::catch(|| {
                submit_and_track(
                    &domain.ledger,
                    &domain.submit_gate,
                    smallvec::SmallVec::new(),
                    None,
                    vec![lease.into()],
                    || assert!(!submit_fault, "submit fault"),
                    |hold| {
                        callback = Some(hold);
                        assert!(!registration_fault, "registration fault");
                    },
                )
                .expect("submission admission");
            });
            let payload = outcome.expect_err("injected submit boundary failure");
            let expected = if submit_fault {
                "submit fault"
            } else {
                "registration fault"
            };
            assert_eq!(
                payload.payload().downcast_ref::<&str>().copied(),
                Some(expected)
            );
            drop(payload);
            let callback = callback.expect("callback retained");
            callback.complete();
            drop(callback);
            assert!(
                probe.is_alive(),
                "uncertain acceptance must retain allocation despite callback"
            );
            assert!(matches!(
                domain.reserve(PreparedCost::default()),
                Err(DomainError::Lost)
            ));
            drop(domain);
            assert!(
                !probe.is_alive(),
                "quarantined allocation releases at owner teardown"
            );
            let recovered = DeviceDomain::new(Arc::clone(device), Arc::clone(queue));
            drop(
                recovered
                    .reserve(PreparedCost::default())
                    .expect("new owner progresses"),
            );
        }
    }

    #[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
    #[test]
    fn mark_lost_while_submit_gate_held_does_not_deadlock() {
        let (device, queue) =
            crate::tests::support::test_device_and_queue("DeviceDomain Mark Lost");
        let domain = DeviceDomain::new(device, queue);
        let _gate = domain.submit_gate.lock();
        domain.mark_lost();
        assert!(domain.is_lost());
    }
}
