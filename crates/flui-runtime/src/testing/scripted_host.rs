//! The one host of the tests that drive an owner (ADR-0635 §3).

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use flui_foundation::geometry::WindowMetrics;
use flui_foundation::{PresentationAddress, UiRuntimeId};
use flui_scheduler::AppLifecycleState;

use crate::frame_rate_demand::FrameRateDemand;
use crate::owner::{
    CommittedInstall, InitializationOutcome, InstallInitialization, InstallReceipt, NativeInstall,
    OwnerEffects, PreparedInstall, PublicationError, RecoveryState, TextSizingFrontier,
};
use crate::ui_runtime::UiRuntime;

/// One call an owner made to its host, or to an installation the host made.
#[derive(Clone, Debug, PartialEq)]
#[expect(missing_docs, reason = "each is the method of `OwnerEffects` it names")]
#[non_exhaustive]
pub enum HostCall {
    RuntimeLifecycle(UiRuntimeId, AppLifecycleState),
    RuntimesStopped(RecoveryState),
    RetireHost(Vec<PresentationAddress>, RecoveryState),
    ResizeSurface(PresentationAddress, WindowMetrics),
    Frame(PresentationAddress),
    Background(UiRuntimeId),
    /// The presentation that retires, and the primary that survives it.
    RetirePresentation(PresentationAddress, Option<PresentationAddress>),
    AfterTurn(RecoveryState),
    TextSizing(PresentationAddress, RecoveryState),
    FrameRateDemandChanged(PresentationAddress, FrameRateDemand),
    RequestContinuation,
    /// [`NativeInstall::commit`] of a [`ScriptedInstall`].
    Commit(PresentationAddress, RecoveryState),
    /// The owner refused to publish what that step brought.
    CommitRefused(PresentationAddress, PublicationError),
    /// [`InstallReceipt::finish`] of a [`ScriptedInstall`].
    Finish(PresentationAddress, InitializationOutcome, RecoveryState),
    /// [`NativeInstall::cancel`] of a [`ScriptedInstall`].
    Cancel(PresentationAddress, RecoveryState),
    /// What a test wrote with [`ScriptedHost::mark`].
    Mark(&'static str),
}

type Hook<F> = RefCell<Option<Rc<F>>>;

type OnRecovery = dyn Fn(&ScriptedHost, RecoveryState);
type OnRuntimeLifecycle = dyn Fn(&ScriptedHost, UiRuntimeId, AppLifecycleState);
type OnRetireHost = dyn Fn(&ScriptedHost, &[PresentationAddress], RecoveryState);
type OnResizeSurface = dyn Fn(&ScriptedHost, PresentationAddress, WindowMetrics);
type OnFrame = dyn Fn(&ScriptedHost, PresentationAddress, &mut UiRuntime);
type OnBackground = dyn Fn(&ScriptedHost, UiRuntimeId, &mut UiRuntime);
type OnRetirePresentation = dyn Fn(&ScriptedHost, PresentationAddress, Option<PresentationAddress>);
type OnTextSizing =
    dyn Fn(&ScriptedHost, TextSizingFrontier, RecoveryState) -> Option<TextSizingFrontier>;
type OnRequestContinuation = dyn Fn(&ScriptedHost) -> bool;
type OnFrameRateDemand = dyn Fn(&ScriptedHost, PresentationAddress, FrameRateDemand);

/// The host of a test: every call an owner makes to it is recorded, and runs the closure the test
/// gave for it.
///
/// ```
/// use flui_runtime::owner::OwnerHost;
/// use flui_runtime::testing::{HostCall, ScriptedHost};
///
/// let host = ScriptedHost::new().after_turn(|host, _| host.mark("turn ended"));
/// let owner = OwnerHost::new();
/// owner.stop_runtimes(&host).expect("an open owner");
/// assert_eq!(host.calls().last(), Some(&HostCall::Mark("turn ended")));
/// ```
///
/// - With no closure a call is recorded and answered as by a host that has no work of its own: a
///   turn without a frame runs [`UiRuntime::pump_background`], a frontier is returned, a
///   continuation is accepted, demand for the refresh rate is not tracked.
/// - A call is recorded before its closure runs, with nothing borrowed, so a call that panics is in
///   the record and a closure may reach the host again. A closure is `Fn`, since it may run inside
///   itself: what it changes is in a `Cell` it captures.
/// - That something did not happen is read from the record. A panic inside a turn is contained by
///   the owner, so the host makes none of its own. An `assert!` of a closure is contained too: what
///   a closure finds wrong it writes with [`mark`](Self::mark), and the test reads it after the turn.
///
/// A clone is the same host. The host does not hold its owner; a closure that captures an
/// [`OwnerHost`](crate::owner::OwnerHost) keeps it alive.
#[derive(Clone, Default)]
pub struct ScriptedHost(Rc<Script>);

#[derive(Default)]
struct Script {
    calls: RefCell<Vec<HostCall>>,
    request_continuation: Hook<OnRequestContinuation>,
    tracks_frame_rate_demand: std::cell::Cell<bool>,
    runtime_lifecycle: Hook<OnRuntimeLifecycle>,
    runtimes_stopped: Hook<OnRecovery>,
    retire_host: Hook<OnRetireHost>,
    resize_surface: Hook<OnResizeSurface>,
    frame: Hook<OnFrame>,
    background: Hook<OnBackground>,
    retire_presentation: Hook<OnRetirePresentation>,
    after_turn: Hook<OnRecovery>,
    text_sizing: Hook<OnTextSizing>,
    frame_rate_demand: Hook<OnFrameRateDemand>,
}

/// The closure of a call, taken out of its cell: it may set another in its place.
fn hook<F: ?Sized>(hook: &Hook<F>) -> Option<Rc<F>> {
    hook.borrow().clone()
}

/// One setter a call: `name(closure)` has the closure run at it.
macro_rules! scripted {
    ($($(#[$doc:meta])* $name:ident: $field:ident, fn($($argument:ty),*) $(-> $answer:ty)?;)+) => {
        $($(#[$doc])*
        #[must_use]
        pub fn $name(
            self,
            run: impl Fn(&ScriptedHost $(, $argument)*) $(-> $answer)? + 'static,
        ) -> Self {
            self.0.$field.replace(Some(Rc::new(run)));
            self
        })+
    };
}

impl ScriptedHost {
    /// A host with no work of its own.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    scripted! {
        /// At [`OwnerEffects::runtime_lifecycle`].
        on_runtime_lifecycle: runtime_lifecycle, fn(UiRuntimeId, AppLifecycleState);
        /// At [`OwnerEffects::runtimes_stopped`].
        on_runtimes_stopped: runtimes_stopped, fn(RecoveryState);
        /// At [`OwnerEffects::retire_host`].
        on_retire_host: retire_host, fn(&[PresentationAddress], RecoveryState);
        /// At [`OwnerEffects::resize_surface`].
        on_resize_surface: resize_surface, fn(PresentationAddress, WindowMetrics);
        /// At [`OwnerEffects::frame`].
        on_frame: frame, fn(PresentationAddress, &mut UiRuntime);
        /// At [`OwnerEffects::background`], in place of the pump.
        on_background: background, fn(UiRuntimeId, &mut UiRuntime);
        /// At [`OwnerEffects::retire_presentation`].
        on_retire_presentation: retire_presentation,
            fn(PresentationAddress, Option<PresentationAddress>);
        /// At [`OwnerEffects::after_turn`].
        after_turn: after_turn, fn(RecoveryState);
        /// At [`OwnerEffects::text_sizing`].
        on_text_sizing: text_sizing,
            fn(TextSizingFrontier, RecoveryState) -> Option<TextSizingFrontier>;
        /// At [`OwnerEffects::request_continuation`]: whether it is accepted.
        on_request_continuation: request_continuation, fn() -> bool;
    }

    /// Ask for the demand for the refresh rate, and run `changed` at each of its edges.
    #[must_use]
    pub fn on_frame_rate_demand(
        self,
        changed: impl Fn(&Self, PresentationAddress, FrameRateDemand) + 'static,
    ) -> Self {
        self.0.frame_rate_demand.replace(Some(Rc::new(changed)));
        self.tracking_frame_rate_demand()
    }

    /// Ask for the demand for the refresh rate. That the owner asks is not in the record: it does
    /// so after each work item.
    #[must_use]
    pub fn tracking_frame_rate_demand(self) -> Self {
        self.0.tracks_frame_rate_demand.set(true);
        self
    }

    /// Refuse every continuation, as a host whose platform is gone.
    #[must_use]
    pub fn refusing_continuations(self) -> Self {
        self.on_request_continuation(|_| false)
    }

    /// Every call so far, in order.
    #[must_use]
    pub fn calls(&self) -> Vec<HostCall> {
        self.0.calls.borrow().clone()
    }

    /// How many calls so far are `wanted`.
    #[must_use]
    pub fn count(&self, wanted: impl Fn(&HostCall) -> bool) -> usize {
        self.0
            .calls
            .borrow()
            .iter()
            .filter(|call| wanted(call))
            .count()
    }

    /// The presentations drawn so far, in order.
    #[must_use]
    pub fn frames(&self) -> Vec<PresentationAddress> {
        let calls = self.0.calls.borrow();
        let frames = calls.iter().filter_map(|call| match call {
            HostCall::Frame(address) => Some(*address),
            _ => None,
        });
        frames.collect()
    }

    /// How many continuations the owner has asked for.
    #[must_use]
    pub fn continuations(&self) -> usize {
        self.count(|call| matches!(call, HostCall::RequestContinuation))
    }

    /// Only what the test wrote with [`mark`](Self::mark), in order.
    #[must_use]
    pub fn marks(&self) -> Vec<&'static str> {
        let calls = self.0.calls.borrow();
        let marks = calls.iter().filter_map(|call| match call {
            HostCall::Mark(mark) => Some(*mark),
            _ => None,
        });
        marks.collect()
    }

    /// Write `mark` into the record: what a closure says of itself, such as that it returns.
    pub fn mark(&self, mark: &'static str) {
        self.record(HostCall::Mark(mark));
    }

    /// The native half of an installation: it publishes with nothing observed of its
    /// window, and writes [`HostCall::Commit`], [`Finish`](HostCall::Finish) and
    /// [`Cancel`](HostCall::Cancel) into this host's record.
    #[must_use]
    pub fn install(&self) -> ScriptedInstall {
        ScriptedInstall {
            host: Rc::downgrade(&self.0),
            commit: None,
            finish: None,
            cancel: None,
            initial: None,
        }
    }

    fn record(&self, call: HostCall) {
        self.0.calls.borrow_mut().push(call);
    }
}

impl std::fmt::Debug for ScriptedHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScriptedHost")
            .field("calls", &self.0.calls)
            .finish_non_exhaustive()
    }
}

impl OwnerEffects for ScriptedHost {
    fn runtime_lifecycle(&self, runtime: UiRuntimeId, state: AppLifecycleState) {
        self.record(HostCall::RuntimeLifecycle(runtime, state));
        if let Some(run) = hook(&self.0.runtime_lifecycle) {
            run(self, runtime, state);
        }
    }

    fn runtimes_stopped(&self, recovery: RecoveryState) {
        self.record(HostCall::RuntimesStopped(recovery));
        if let Some(run) = hook(&self.0.runtimes_stopped) {
            run(self, recovery);
        }
    }

    fn retire_host(&self, presentations: &[PresentationAddress], recovery: RecoveryState) {
        self.record(HostCall::RetireHost(presentations.to_vec(), recovery));
        if let Some(run) = hook(&self.0.retire_host) {
            run(self, presentations, recovery);
        }
    }

    fn resize_surface(&self, address: PresentationAddress, metrics: WindowMetrics) {
        self.record(HostCall::ResizeSurface(address, metrics));
        if let Some(run) = hook(&self.0.resize_surface) {
            run(self, address, metrics);
        }
    }

    fn frame(&self, address: PresentationAddress, runtime: &mut UiRuntime) {
        self.record(HostCall::Frame(address));
        if let Some(run) = hook(&self.0.frame) {
            run(self, address, runtime);
        }
    }

    fn background(&self, id: UiRuntimeId, runtime: &mut UiRuntime) {
        self.record(HostCall::Background(id));
        match hook(&self.0.background) {
            Some(run) => run(self, id, runtime),
            None => runtime.pump_background(),
        }
    }

    fn retire_presentation(
        &self,
        address: PresentationAddress,
        surviving_primary: Option<PresentationAddress>,
    ) {
        self.record(HostCall::RetirePresentation(address, surviving_primary));
        if let Some(run) = hook(&self.0.retire_presentation) {
            run(self, address, surviving_primary);
        }
    }

    fn after_turn(&self, recovery: RecoveryState) {
        self.record(HostCall::AfterTurn(recovery));
        if let Some(run) = hook(&self.0.after_turn) {
            run(self, recovery);
        }
    }

    fn text_sizing(
        &self,
        frontier: TextSizingFrontier,
        recovery: RecoveryState,
    ) -> Option<TextSizingFrontier> {
        self.record(HostCall::TextSizing(frontier.address(), recovery));
        match hook(&self.0.text_sizing) {
            Some(run) => run(self, frontier, recovery),
            None => Some(frontier),
        }
    }

    fn tracks_frame_rate_demand(&self) -> bool {
        self.0.tracks_frame_rate_demand.get()
    }

    fn frame_rate_demand_changed(&self, address: PresentationAddress, demand: FrameRateDemand) {
        self.record(HostCall::FrameRateDemandChanged(address, demand));
        if let Some(run) = hook(&self.0.frame_rate_demand) {
            run(self, address, demand);
        }
    }

    fn request_continuation(&self) -> bool {
        self.record(HostCall::RequestContinuation);
        hook(&self.0.request_continuation).is_none_or(|run| run(self))
    }
}

type Step = Box<dyn FnOnce(&ScriptedHost)>;
type FinishStep = Box<dyn FnOnce(&ScriptedHost, InitializationOutcome)>;

/// The native half of an installation, and after the commit its receipt, for tests. Made by
/// [`ScriptedHost::install`].
///
/// A step runs its closure with what the test may reach again: the host's owner is not borrowed
/// and no runtime is out of it. What a closure captures is dropped with the installation, whether
/// its step ran or not.
pub struct ScriptedInstall {
    host: Weak<Script>,
    commit: Option<Step>,
    finish: Option<FinishStep>,
    cancel: Option<Step>,
    initial: Option<Box<dyn FnOnce(PresentationAddress) -> InstallInitialization>>,
}

impl ScriptedInstall {
    /// Run `step` before the halves are published. One that shuts the owner down has the
    /// publication refused.
    #[must_use]
    pub fn on_commit(mut self, step: impl FnOnce(&ScriptedHost) + 'static) -> Self {
        self.commit = Some(Box::new(step));
        self
    }

    /// Run `step` once the initialization has ended.
    #[must_use]
    pub fn on_finish(
        mut self,
        step: impl FnOnce(&ScriptedHost, InitializationOutcome) + 'static,
    ) -> Self {
        self.finish = Some(Box::new(step));
        self
    }

    /// Run `step` where the owner closed first, after the proposal is dropped.
    #[must_use]
    pub fn on_cancel(mut self, step: impl FnOnce(&ScriptedHost) + 'static) -> Self {
        self.cancel = Some(Box::new(step));
        self
    }

    /// Have the owner apply what `initial` says of the published presentation.
    #[must_use]
    pub fn starting_with(
        mut self,
        initial: impl FnOnce(PresentationAddress) -> InstallInitialization + 'static,
    ) -> Self {
        self.initial = Some(Box::new(initial));
        self
    }
}

impl std::fmt::Debug for ScriptedInstall {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScriptedInstall").finish_non_exhaustive()
    }
}

/// The host of a step. A test holds its host for as long as it drives the owner.
fn host_of(host: &Weak<Script>) -> ScriptedHost {
    ScriptedHost(host.upgrade().unwrap_or_default())
}

impl NativeInstall for ScriptedInstall {
    fn commit(
        mut self: Box<Self>,
        prepared: PreparedInstall,
        recovery: RecoveryState,
    ) -> Option<CommittedInstall> {
        let host = host_of(&self.host);
        host.record(HostCall::Commit(prepared.address(), recovery));
        if let Some(step) = self.commit.take() {
            step(&host);
        }
        let address = prepared.address();
        let owner = prepared.owner()?;
        match owner.publication(prepared) {
            Ok(permit) => {
                let _ = permit.commit();
            }
            Err(refused) => {
                host.record(HostCall::CommitRefused(address, refused.error));
                return None;
            }
        }
        let initial = match self.initial.take() {
            Some(initial) => initial(address),
            None => InstallInitialization {
                address,
                observations: Vec::new(),
                lifecycle: None,
            },
        };
        Some(CommittedInstall {
            initial,
            receipt: Box::new(ScriptedReceipt {
                address,
                install: self,
            }),
        })
    }

    fn cancel(mut self: Box<Self>, prepared: PreparedInstall, recovery: RecoveryState) {
        let host = host_of(&self.host);
        host.record(HostCall::Cancel(prepared.address(), recovery));
        drop(prepared);
        if let Some(step) = self.cancel.take() {
            step(&host);
        }
    }
}

struct ScriptedReceipt {
    address: PresentationAddress,
    install: Box<ScriptedInstall>,
}

impl InstallReceipt for ScriptedReceipt {
    fn finish(mut self: Box<Self>, outcome: InitializationOutcome, recovery: RecoveryState) {
        let host = host_of(&self.install.host);
        host.record(HostCall::Finish(self.address, outcome, recovery));
        if let Some(step) = self.install.finish.take() {
            step(&host, outcome);
        }
    }
}
