//! [`Headless`]: the connection of a view mounted in process, on a virtual clock (ADR-0400 §1).

use std::num::NonZeroU32;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use flui_foundation::geometry::{Size, WindowMetrics};
use flui_foundation::panic::FirstPanic;
use flui_protocol::client::{
    ActionReport, CallError, ClockAdvance, ClockReading, Connection, EndChecks, FRAME,
    SETTLE_LIMIT, VirtualClock,
};
use flui_protocol::error::{ErrorCode, ErrorObject};
use flui_protocol::input::{ActionSequence, InputParams};
use flui_protocol::method::{
    InputInject, InputReleaseActions, TargetsWindow, WaitUntil, WindowMethod,
};
use flui_protocol::report::{Check, Outcome, UnpassedCheck};
use flui_protocol::session::{ClientRole, WindowParams};
use flui_protocol::tree::WindowId;
use flui_protocol::wait::{Condition, SettleScope, WaitEnd, WaitOutcome, WaitParams};
use flui_rendering::pipeline::PipelineOwner;
use flui_view::dev_agent::{AgentAnswer, AgentWindow, DevAgentHook, WindowLease};
use flui_view::{BoxedView, IntoView, ViewExt as _};

use super::report::{TestReport, write_report};
use super::residue::TreeCounts;
use super::root::RootSlot;
use super::target::sealed::Ends;
use super::window::{TestWindow, WindowStorage};
use crate::FrameReport;
use crate::drop_ledger::DropLedger;
use crate::host::{HeadlessDevAgent, HeadlessHost, KitStorage};
use flui_platform::TargetPlatform;
use flui_platform::testing::{MemoryStorage, RunId};

/// How much of the connection's clock a call that the window serves at once may still take to
/// be answered, past what its parameters say the window may hold it for
/// ([`TargetsWindow::holds_for`]).
const ANSWER_LIMIT: Duration = Duration::from_secs(1);

/// The owner turns the end of a test runs for what the unmount and the release queued, at most.
const RELEASE_TURNS: usize = 16;

/// What a [`Headless`] connection attaches to its window: the development agent it is handed.
#[derive(Debug)]
pub struct ObservedWindow {
    /// The window's driver lease, through which every call goes; `None` once the test ended.
    lease: Option<WindowLease>,
    /// The window the lease drives: a clone keeps its semantics collected while it lives.
    _window: AgentWindow,
    /// WindowHandles alive so the window keeps its agent: dropping it detaches.
    agent: Option<HeadlessDevAgent>,
}

/// What a [`Headless`] host with no agent attaches to its window: nothing, the state a cost
/// baseline holds (ADR-0400 §1, ADR-0396 §1).
///
/// Nothing resolves a locator, so `Headless<UnobservedWindow>` is no
/// [`Connection`]: its tester pumps, reads its frame in process
/// ([`Tester::frame`](super::Tester::frame)), measures
/// ([`Tester::measure`](super::Tester::measure)) and plays a gesture as it was built
/// ([`Tester::perform`](super::Tester::perform)) as host input, and a scenario over a
/// `Connection` does not compile for it. The window collects no semantics, as no assistive
/// technology asked for them.
#[derive(Debug)]
pub struct UnobservedWindow {
    _private: (),
}

/// The connection of a view mounted in process, as `run_app` mounts it, on a virtual clock
/// (ADR-0400 §1).
///
/// The connection owns a private [`HeadlessHost`] and, on [`ObservedWindow`], the window's
/// development agent: every call goes to the agent through the window's one driver lease, so a
/// scenario's finders, input and conditions are evaluated in the application, as on a device.
///
/// - A read is one owner turn with no frame (`HeadlessHost::owner_turn`): it applies the
///   commands queued since the last turn and presents nothing, so it does not change the frame
///   number.
/// - An act or a wait the window holds runs the host's loop until it is answered
///   ([`HeadlessHost::run_until_answered`]): each turn at the one list's wake, the application's
///   timers included, so a wait's limit is reached in virtual time. An act ends with an owner
///   turn that drains what its frames queued.
/// - [`VirtualClock::advance`] moves the clock in frames, and keeps what they did for
///   [`Frame::report`](crate::frame::Frame::report).
/// - The mounted view sits in a slot under a root that forms no render object and publishes no
///   semantics node, so [`Tester::replace_root`](super::Tester::replace_root) is a rebuild of that
///   root and a frame.
///
/// `S` is what is attached to the window: [`ObservedWindow`], its agent, or [`UnobservedWindow`],
/// nothing.
pub struct Headless<S = ObservedWindow> {
    /// The host; `None` once the end of the test closed its window and retired its runtime.
    host: Option<HeadlessHost>,
    /// The view under test, which the root attached to the host builds.
    root: RootSlot,
    attached: S,
    window: WindowId,
    ledger: DropLedger,
    /// What the frames of the last [`VirtualClock::advance`] or root replacement did, summed in
    /// place: like `per_frame`, made with room for every rebuild reason, so an advance inside
    /// [`Tester::measure`](super::Tester::measure) adds no allocation of the tester's to the count.
    advanced: FrameReport,
    /// The frame an advance is reading, written over for each one before it joins `advanced`.
    per_frame: FrameReport,
    /// Whether the end of the test runs: the calls of its settle and audit raise no paint or
    /// destructor panic,
    /// which the end raises once after them ([`Headless::raise_contained_panic`]).
    ending: bool,
    /// The storage backing this run and its per-run id (`None` when mounted
    /// [`without_storage`](TestWindow::without_storage) or after the test has ended).
    storage: Option<(MemoryStorage, RunId)>,
    /// The platform whose conventions the window follows, if fixed.
    platform: Option<TargetPlatform>,
    /// Whether the window plays a browser's page.
    in_browser: bool,
    /// Whether the application is currently in the mobile background.
    in_background: bool,
}

impl<S: std::fmt::Debug> std::fmt::Debug for Headless<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Headless")
            .field("window", &self.window)
            .field("attached", &self.attached)
            .field("ended", &self.host.is_none())
            .finish_non_exhaustive()
    }
}

/// Hands the windows the host opens to the connection, over a channel: the hook is `Send`, and
/// the connection reads it on the owner thread.
pub(crate) struct Windows(pub(crate) Sender<AgentWindow>);

impl DevAgentHook for Windows {
    fn attach(&mut self) -> bool {
        true
    }

    fn window_opened(&mut self, window: AgentWindow) {
        // The receiver is the connection's, alive until the mount took the window.
        let _ = self.0.send(window);
    }
}

/// The host `window` describes, with no root attached and no agent.
///
/// # Panics
///
/// When a registration of `window` conflicts with another, or its launch URL is refused.
fn open(window: &TestWindow) -> (HeadlessHost, Option<(MemoryStorage, RunId)>) {
    let storage = match &window.storage {
        WindowStorage::Fresh => Some(MemoryStorage::new()),
        WindowStorage::Given(storage) => Some(storage.clone()),
        WindowStorage::Absent => None,
    };
    let mut storage_run = None;
    let run_storage = storage.map(|storage| {
        let (for_run, handle) = storage.for_run();
        storage_run = Some((storage, handle));
        for_run
    });
    let mut host = HeadlessHost::with_application(
        window.headless(),
        run_storage.map(|storage| KitStorage {
            host: std::sync::Arc::new(storage),
            provided: None,
        }),
        window.registrations.clone(),
    );
    if let Some(open) = window.renderer.clone() {
        host.draw_with(open);
    }
    // The mount pumps twice: a paint or destructor panic of its frames is raised by the test's first verb
    // ([`Headless::raise_contained_panic`]), not by the second pump.
    host.raise_contained_panics_elsewhere();
    host.set_open_declarations(window.declarations);
    if let Some(url) = &window.launch_url
        && let Err(refused) = host.open_url(host.primary_window(), url)
    {
        panic!("the application was launched with a URL it refuses, {url:?}: {refused}");
    }
    (host, storage_run)
}

impl Headless<ObservedWindow> {
    /// Mount `view` in `window`, as `run_app` mounts it: the window is handed to its agent before
    /// the root attaches, and two frames are presented, since semantics publish from the frame
    /// after the agent took the window.
    ///
    /// # Panics
    ///
    /// When a registration of `window` conflicts with another, or a first frame fails.
    pub(crate) fn mount(view: impl IntoView, window: &TestWindow) -> Self {
        let (opened, windows): (Sender<AgentWindow>, Receiver<AgentWindow>) = channel();
        let mut agent = HeadlessDevAgent::attach(Windows(opened));
        let (host, storage) = open(window);
        let mut host = host.with_dev_agent(&mut agent);
        let (root, slot_root) = RootSlot::new(view.into_view().boxed());
        host.attach_root(slot_root)
            .expect("BUG: a fresh host has no root attached");
        let _ = host.pump(FRAME);
        let agent_window = windows
            .try_recv()
            .expect("BUG: a host with an attached agent hands it its window");
        let mut asked = agent_window
            .lease(ClientRole::Driver)
            .expect("BUG: a fresh window admits a driver lease");
        // The owner delivers the lease at its next turn.
        host.owner_turn();
        let lease = asked
            .try_take()
            .expect("BUG: the owner's turn delivers a lease it admits")
            .expect("BUG: a fresh window admits a driver lease");
        // The window collects semantics from the frame after its agent took it.
        let _ = host.pump(FRAME);
        Self {
            window: agent_window.id(),
            host: Some(host),
            root,
            attached: ObservedWindow {
                lease: Some(lease),
                _window: agent_window,
                agent: Some(agent),
            },
            ledger: DropLedger::new(),
            advanced: FrameReport::reserved(),
            per_frame: FrameReport::reserved(),
            ending: false,
            storage,
            platform: window.platform(),
            in_browser: window.in_browser,
            in_background: false,
        }
    }

    /// The call had no answer: the lease's input is asked to be released, and whether the agent
    /// answered that it did is read, never assumed.
    fn unanswered(&mut self, may_have_run: bool) -> CallError {
        let released = match (&self.attached.lease, self.host.as_mut()) {
            (Some(lease), Some(host)) => lease
                .call::<InputReleaseActions>(WindowParams::new(self.window))
                .ok()
                .and_then(|mut release| {
                    host.owner_turn();
                    release
                        .try_take()
                        .or_else(|| host.run_until_answered(&mut release, FRAME, ANSWER_LIMIT))
                })
                .is_some_and(|released| released.is_ok()),
            _ => false,
        };
        CallError::Unanswered {
            may_have_run,
            released,
        }
    }
}

impl Headless<UnobservedWindow> {
    /// Mount `view` in `window` with no agent attached, and present its first frame.
    ///
    /// # Panics
    ///
    /// When a registration of `window` conflicts with another, or the first frame fails.
    pub(crate) fn mount_unobserved(view: impl IntoView, window: &TestWindow) -> Self {
        let (mut host, storage) = open(window);
        let (root, slot_root) = RootSlot::new(view.into_view().boxed());
        host.attach_root(slot_root)
            .expect("BUG: a fresh host has no root attached");
        let _ = host.pump(FRAME);
        // The agent names a window by its presentation (`w<n>` on the wire): the same name, so a
        // diagnosis reads alike at both depths.
        let window_id = WindowId::from_u64(host.ui_runtime().presentation_id().as_u64())
            .expect("BUG: a presentation id packs a non-zero generation");
        Self {
            host: Some(host),
            root,
            attached: UnobservedWindow { _private: () },
            window: window_id,
            ledger: DropLedger::new(),
            advanced: FrameReport::reserved(),
            per_frame: FrameReport::reserved(),
            ending: false,
            storage,
            platform: window.platform(),
            in_browser: window.in_browser,
            in_background: false,
        }
    }
}

impl<S> Headless<S> {
    /// The host's own list of causes (`HeadlessHost::unsettled`), both halves of it, waited
    /// on by pumping frames of at most [`FRAME`] until it is empty or exactly `limit` of the
    /// virtual clock has passed, as [`VirtualClock::advance`] steps. A zero `limit` runs no
    /// frame and answers what is running now.
    ///
    /// The wait has no [`WaitEnd::Idle`] end: no agent answers for the window, so background
    /// work the test holds (the one cause only the test clears) waits out `limit` and is named
    /// as what did not settle.
    pub(crate) fn settle_on_host(&mut self, limit: Duration) -> Result<WaitOutcome, CallError> {
        self.raise_contained_panic();
        let host = self.host.as_mut().ok_or_else(ended)?;
        let before = host.sink().submits();
        let mut left = limit;
        let mut outcome = WaitOutcome::default();
        outcome.scope = SettleScope::Complete;
        outcome.end = loop {
            let unsettled = host.unsettled_causes();
            if unsettled.is_empty() {
                break WaitEnd::Satisfied;
            }
            if left.is_zero() {
                outcome.unsettled = unsettled.causes().cloned().collect();
                break WaitEnd::Unsatisfied;
            }
            let step = left.min(FRAME);
            let _ = host.pump(step);
            left -= step;
        };
        outcome.frames = host.sink().submits().saturating_sub(before);
        Ok(outcome)
    }

    /// Raises the first paint panic, or panic of a late destructor, the frames before this step reported and
    /// the test did not take ([`Tester::take_paint_panics`](super::Tester::take_paint_panics),
    /// [`Tester::take_destructor_panics`](super::Tester::take_destructor_panics)):
    /// the frame of either is presented (ADR-0478, ADR-0541 §4), so a test that does not expect one
    /// fails at its next verb or its end, as a pump of [`HeadlessHost`] fails.
    #[track_caller]
    pub(crate) fn raise_contained_panic(&self) {
        if let Some(host) = &self.host
            && !self.ending
        {
            host.raise_contained_panic();
        }
    }

    /// Whether the application closed the window the connection drives: its agent answers
    /// nothing about it, and its trees are gone with its presentation.
    fn window_closed(&self) -> bool {
        self.host
            .as_ref()
            .is_some_and(|host| host.is_closed(host.primary_window()))
    }

    /// The ledger the end of the test checks: every sentinel planted from it must have been
    /// dropped once the root is unmounted and what it held released.
    pub(crate) fn ledger(&self) -> &DropLedger {
        &self.ledger
    }

    /// The window the connection drives.
    pub(crate) fn window_id(&self) -> WindowId {
        self.window
    }

    /// The host, `None` once the end of the test retired it.
    pub(crate) fn host(&self) -> Option<&HeadlessHost> {
        self.host.as_ref()
    }

    /// The storage backing this run, or `None` when mounted without storage or ended.
    pub(crate) fn storage(&self) -> Option<&MemoryStorage> {
        self.storage.as_ref().map(|(storage, _)| storage)
    }

    /// Whether the window has closed (or the test has already ended).
    pub(crate) fn is_closed(&self) -> bool {
        self.host
            .as_ref()
            .is_none_or(|host| host.is_closed(host.primary_window()))
    }

    /// The platform whose conventions the window follows, if fixed.
    pub(crate) fn platform(&self) -> Option<TargetPlatform> {
        self.platform
    }

    /// Whether the window plays a browser's page.
    pub(crate) fn in_browser(&self) -> bool {
        self.in_browser
    }

    /// Whether the application is currently in the mobile background.
    pub(crate) fn in_background(&self) -> bool {
        self.in_background
    }

    /// Record whether the application is in the mobile background.
    pub(crate) fn set_in_background(&mut self, value: bool) {
        self.in_background = value;
    }

    /// Kill the running application without normal quit, close-guard, or session-end delivery,
    /// cancelling uncommitted writes before dropping the runtime and returning the storage.
    pub(crate) fn kill(&mut self) -> Option<MemoryStorage> {
        let storage = self.storage.take().map(|(storage, run)| {
            storage.kill_run(run);
            storage
        });
        let mut first = FirstPanic::new();
        first.retire(self.root.release());
        first.retire(self.host.take());
        first.resume();
        storage
    }

    /// What the frames of the last [`VirtualClock::advance`], or the frame of the last
    /// [`replace_root`](Self::replace_root), did.
    pub(crate) fn advanced(&self) -> &FrameReport {
        &self.advanced
    }

    pub(crate) fn host_mut(&mut self) -> Result<&mut HeadlessHost, CallError> {
        self.host.as_mut().ok_or_else(ended)
    }

    /// Replace the view under test with `view` and present the next frame: at once, or when a
    /// dropped frame's retry is due. What that frame did is kept for
    /// [`Frame::report`](crate::frame::Frame::report), as an advance keeps its frames'.
    ///
    /// The slot's copy of the view it replaces is dropped with no borrow of the slot held; the
    /// element built from that view keeps its own until the frame rebuilds the slot root, which
    /// updates the tree in place or replaces it. A panic in that frame, a `dispose` or a state's `Drop`
    /// of what it replaces among them, unwinds as an advance's does; one of a replaced view's
    /// `Drop`, which runs once the frame is out, is raised by the next verb.
    pub(crate) fn replace_root(&mut self, view: BoxedView) -> Result<(), CallError> {
        self.raise_contained_panic();
        let host = self.host.as_mut().ok_or_else(ended)?;
        drop(self.root.replace(view));
        let due = host.time_to_next_frame().unwrap_or(Duration::ZERO);
        self.advanced.clear();
        host.pump_reported_into(due, &mut self.per_frame);
        self.advanced += &self.per_frame;
        Ok(())
    }

    /// Resize the window to `to` logical pixels over `frames` frames of [`FRAME`], as a user's
    /// drag of its edge does: before each frame the host delivers the next size on the straight
    /// line from the current one, by a runner's path ([`HeadlessHost::set_logical_size`]), and
    /// the last frame is at `to`. What those frames did is kept for
    /// [`Frame::report`](crate::frame::Frame::report), as an advance keeps its frames'.
    ///
    /// A target with no metrics at the window's scale is refused before any size changes, so
    /// every size on the way has metrics too: each side moves monotonically between two sides
    /// that have them.
    pub(crate) fn resize(
        &mut self,
        to: flui_platform::WindowExtent,
        frames: NonZeroU32,
    ) -> Result<(), CallError> {
        self.raise_contained_panic();
        let host = self.host.as_mut().ok_or_else(ended)?;
        let window = host.primary_window();
        let state = flui_platform::PlatformWindow::state(host.window_of(window));
        let scale = state
            .metrics
            .expect("BUG: an open headless window reports the metrics it was opened with")
            .scale();
        if let Err(refused) = WindowMetrics::from_logical(to.get(), scale) {
            return Err(CallError::Failed(ErrorObject::new(
                ErrorCode::InvalidArgument,
                format!("the window cannot be resized to {to:?}: {refused}"),
            )));
        }
        let from = state.content_size.get();
        let target = to.get();
        let total = f64::from(frames.get());
        self.advanced.clear();
        for frame in 1..=frames.get() {
            let size = if frame == frames.get() {
                to
            } else {
                let along = f64::from(frame) / total;
                flui_platform::WindowExtent::try_new(Size::new(
                    from.width + (target.width - from.width) * along,
                    from.height + (target.height - from.height) * along,
                ))
                .expect("BUG: a point between two extents is finite and not negative")
            };
            host.set_logical_size(window, size);
            host.pump_reported_into(FRAME, &mut self.per_frame);
            self.advanced += &self.per_frame;
        }
        Ok(())
    }

    fn reading(&self) -> ClockReading {
        match &self.host {
            Some(host) => {
                let mut reading = ClockReading::new(host.clock().elapsed(), true);
                reading.frame = Some(host.sink().submits());
                reading
            }
            None => ClockReading::new(Duration::ZERO, true),
        }
    }

    /// The `semantics` check: what a screen reader was told of the window is what its render tree
    /// says now. A window that runs no frames keeps the semantics of the last one it ran, so it is
    /// not read.
    fn stale_semantics(&self) -> Option<UnpassedCheck> {
        let host = self.host.as_ref()?;
        let runtime = host.try_ui_runtime()?;
        if !runtime.runs_frames() {
            return None;
        }
        let window = host.primary_window().presentation_id();
        let pipeline = runtime.probe().widgets(window).pipeline_owner()?;
        let parted = pipeline.with_mut(PipelineOwner::stale_semantics)?;
        UnpassedCheck::try_from_check(Check::new(
            "semantics",
            Outcome::Failed {
                reason: format!(
                    "a render object changed what it says or where it stands and marked nothing, so \
                     what the window published is stale: {parted}"
                ),
            },
        ))
    }

    /// The `recompute` check ([`Self::stale_at_the_end`]), where the tree is whole: its frames
    /// run the application's code, and a panic in them is held in `first`.
    fn hold_to_recomputation(
        &mut self,
        first: &mut FirstPanic,
        checks: &EndChecks,
        unpassed: &mut Vec<UnpassedCheck>,
    ) {
        if !checks.settle || first.is_held() || self.window_closed() {
            return;
        }
        self.ending = true;
        let stale = first.contain(|| self.stale_at_the_end());
        self.ending = false;
        first.contain(|| self.raise_contained_panic());
        unpassed.extend(stale.flatten());
    }

    /// The end checks of ADR-0400 §7 from the unmount on, in order; the settle and the audit
    /// are the caller's, a panic in the settle held in `first`.
    ///
    /// The settle, the unmount and the turns after it run the application's code (a timer, a
    /// `dispose`, a `Drop`): a panic in any of them is held in `first` while the unmount and
    /// `lease`'s release still run, and it is handed back, the first failure, with the checks that
    /// would read the tree it left half unmounted not made.
    fn teardown(
        &mut self,
        mut first: FirstPanic,
        lease: Option<WindowLease>,
        checks: &EndChecks,
        unpassed: &mut Vec<UnpassedCheck>,
    ) -> FirstPanic {
        // Unmount the root, keeping the window and the runtime, and run what it dropped.
        if let Some(host) = self.host.as_mut() {
            host.end_activity(&mut first);
            first.contain(|| {
                host.unmount_root();
                let _ = host.pump(Duration::ZERO);
            });
        }
        // The slot still holds the view the root last built: what that view holds is let go
        // before the ledger is read.
        first.retire(self.root.release());
        // Release the lease, which queues the release of what it holds.
        first.retire(lease);
        if let Some(host) = self.host.as_mut() {
            first.contain(|| {
                for _ in 0..RELEASE_TURNS {
                    host.owner_turn();
                    if host.time_to_next_frame() != Some(Duration::ZERO) {
                        break;
                    }
                    let _ = host.pump(Duration::ZERO);
                }
            });
        }
        // What the unmount removed is destroyed by the turns above.
        first.contain(|| self.raise_contained_panic());
        if first.is_held() {
            return first;
        }
        if checks.drop_ledger && self.ledger.live() > 0 {
            unpassed.extend(UnpassedCheck::try_from_check(Check::new(
                "drop_ledger",
                Outcome::Failed {
                    reason: format!(
                        "{} of {} values planted in the tester's ledger were not dropped",
                        self.ledger.live(),
                        self.ledger.planted()
                    ),
                },
            )));
        }
        if checks.left_behind
            && let Some(host) = &self.host
        {
            let unsettled = host.unsettled_causes();
            if !unsettled.is_empty() {
                let check = Check::new(
                    "left_behind",
                    Outcome::Failed {
                        reason: "the application keeps work once its root is unmounted: a timer, \
                                 a ticker or background work was left behind"
                            .to_owned(),
                    },
                );
                unpassed.extend(UnpassedCheck::try_from_check(
                    check.causes(unsettled.causes()),
                ));
            }
            if let Some(reason) = TreeCounts::of(host).residue() {
                unpassed.extend(UnpassedCheck::try_from_check(Check::new(
                    "left_behind",
                    Outcome::Failed { reason },
                )));
            }
        }
        first
    }

    /// The last of the end: close the window and retire the runtime, then let `agent` go; a panic
    /// held from the teardown is the test's failure, and what the checks before it found goes to
    /// the test's output, since a panic carries no report.
    fn conclude(
        &mut self,
        mut first: FirstPanic,
        agent: Option<HeadlessDevAgent>,
        unpassed: Vec<UnpassedCheck>,
    ) -> Vec<UnpassedCheck> {
        first.retire(self.host.take());
        self.storage = None;
        first.retire(agent);
        if first.is_held() {
            write_report(&TestReport {
                unpassed,
                soft: Vec::new(),
                skipped: None,
            });
            first.resume();
            return Vec::new();
        }
        unpassed
    }
}

/// What a call after the end of the test answers.
fn ended() -> CallError {
    CallError::Failed(ErrorObject::new(
        ErrorCode::Gone,
        "the test has ended: its window is closed",
    ))
}

impl Connection for Headless<ObservedWindow> {
    fn window(&mut self) -> Result<WindowId, CallError> {
        Ok(self.window)
    }

    fn call<M: WindowMethod>(&mut self, mut params: M::Params) -> Result<M::Output, CallError> {
        self.raise_contained_panic();
        params.address(self.window);
        let holds = params.holds_for();
        // A call that does not repeat may have run when its answer does not come (ADR-0421 §4).
        let repeats = M::repeats(&params);
        let lease = self.attached.lease.as_ref().ok_or_else(ended)?;
        let mut answer: AgentAnswer<M::Output> =
            lease.call::<M>(params).map_err(CallError::Failed)?;
        let host = self.host_mut()?;
        host.owner_turn();
        // A read the turn answered runs no frame (ADR-0400 §4).
        let answered = answer.try_take().or_else(|| {
            let answered =
                host.run_until_answered(&mut answer, FRAME, holds.saturating_add(ANSWER_LIMIT));
            // What the frames that served it queued is drained before the answer is handed
            // back, so a failure the step caused is the step's.
            host.owner_turn();
            answered
        });
        match answered {
            Some(answered) => answered.map_err(CallError::Failed),
            None => Err(self.unanswered(!repeats)),
        }
    }

    fn wait(&mut self, condition: &Condition, limit: Duration) -> Result<WaitOutcome, CallError> {
        let timeout_ms = u64::try_from(limit.as_millis()).unwrap_or(u64::MAX);
        self.call::<WaitUntil>(
            WaitParams::new(self.window, condition.clone()).timeout_ms(timeout_ms),
        )
    }

    fn perform(&mut self, actions: &ActionSequence) -> Result<ActionReport, CallError> {
        self.call::<InputInject>(InputParams::new(self.window, actions.clone()))
            .map(ActionReport::from)
    }

    fn now(&self) -> ClockReading {
        self.reading()
    }

    fn finish(&mut self, checks: &EndChecks) -> Vec<UnpassedCheck> {
        let mut unpassed = Vec::new();
        if self.host.is_none() {
            return unpassed;
        }
        // The settle runs frames, so the application's timers and callbacks: a panic
        // in one is held, and the unmount and the lease's release still run. The audit answers
        // without a frame.
        let mut first = FirstPanic::new();
        self.ending = true;
        // A window the application closed, before the end or in the settle's own frames, has
        // no agent to answer and no tree to audit: the settle goes on over the host's own list,
        // which still holds the application's timers and background work, and the audit has
        // nothing to read.
        if checks.settle {
            // A cause that repeats keeps the frame at the limit: the checks after it read that
            // frame, and what the unmount does not clear fails `left_behind`.
            let waited = first.contain(|| match self.wait(&Condition::Settled, SETTLE_LIMIT) {
                Err(_) if self.window_closed() => self.settle_on_host(SETTLE_LIMIT),
                waited => waited,
            });
            unpassed.extend(waited.as_ref().and_then(EndChecks::judge_settle));
        }
        if !self.window_closed() {
            unpassed.extend(checks.audited(self));
        }
        // A paint or destructor panic the test did not take fails its end, the settle's frames included, once
        // the settle and the audit ran.
        self.ending = false;
        first.contain(|| self.raise_contained_panic());
        // Describing the tree again runs the application's code, and a tree a panic broke is not read.
        if checks.semantics && !first.is_held() && !self.window_closed() {
            let stale = first.contain(|| self.stale_semantics());
            unpassed.extend(stale.flatten());
        }
        self.hold_to_recomputation(&mut first, checks, &mut unpassed);
        let lease = self.attached.lease.take();
        let first = self.teardown(first, lease, checks, &mut unpassed);
        let agent = self.attached.agent.take();
        self.conclude(first, agent, unpassed)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn write_frame_capture(
        &mut self,
        step: u64,
        directory: &std::path::Path,
    ) -> flui_protocol::client::FrameCaptureWrite {
        self.write_capture(step, directory)
    }
}

impl Ends for Headless<UnobservedWindow> {
    fn reading(&self) -> ClockReading {
        Headless::reading(self)
    }

    /// The host's own list of causes, waited on as [`Headless::settle_on_host`] waits.
    fn settle(&mut self, limit: Duration) -> Result<WaitOutcome, CallError> {
        self.settle_on_host(limit)
    }

    /// `actions` lowered into host input once ([`flui_runtime::input_lowering::host_input`])
    /// and played on the host's clock from its reading now (`HeadlessHost::play`): each input
    /// dispatched to the window at its instant, a frame at the end of each tick. It ends as an
    /// act on the agent's path ends, with an owner turn that drains what its frames queued.
    ///
    /// The host has no driver lease, so each sequence starts with nothing held: one that ends
    /// holding a key or a pointer is refused, as is one whose pointer goes down before a move of
    /// its own and one the agent refuses; the refusal is the error object the agent answers it
    /// with, and nothing of the sequence is played.
    fn perform(&mut self, actions: &ActionSequence) -> Result<(), CallError> {
        self.raise_contained_panic();
        let window = self.window;
        let host = self.host.as_mut().ok_or_else(ended)?;
        host.play(actions)
            .map_err(|refused| CallError::Failed(refused.into_error(window)))?;
        host.owner_turn();
        Ok(())
    }

    /// The end of ADR-0400 §7 a host with no agent can run: the settle, on the host's own list
    /// and its loop; the unmount; the drops; the ledger; what is left behind. Neither the audit nor
    /// the published semantics are among them, since nothing collects them: the tree a cost scenario measures
    /// is audited by the scenario's test over an [`ObservedWindow`] connection.
    fn end(&mut self, checks: &EndChecks) -> Vec<UnpassedCheck> {
        let mut unpassed = Vec::new();
        if self.host.is_none() {
            return unpassed;
        }
        // The settle runs the application's frames: a panic in one is held, and the unmount
        // still runs.
        let mut first = FirstPanic::new();
        self.ending = true;
        if checks.settle {
            let waited = first.contain(|| self.settle(SETTLE_LIMIT));
            unpassed.extend(waited.as_ref().and_then(EndChecks::judge_settle));
        }
        // A paint or destructor panic the test did not take fails its end, the settle's frames included, once
        // the settle and the audit ran.
        self.ending = false;
        first.contain(|| self.raise_contained_panic());
        self.hold_to_recomputation(&mut first, checks, &mut unpassed);
        let first = self.teardown(first, None, checks, &mut unpassed);
        self.conclude(first, None, unpassed)
    }

    fn outline(&mut self, _window: WindowId) -> String {
        "(no agent is attached to the window, so its semantics are not read: read its frame with \
         `Tester::frame`)"
            .to_owned()
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn write_capture(
        &mut self,
        step: u64,
        directory: &std::path::Path,
    ) -> flui_protocol::client::FrameCaptureWrite {
        Headless::write_capture(self, step, directory)
    }
}

impl<S> VirtualClock for Headless<S> {
    fn advance(&mut self, by: Duration) -> Result<ClockAdvance, CallError> {
        self.raise_contained_panic();
        let host = self.host.as_mut().ok_or_else(ended)?;
        let before = host.sink().submits();
        self.advanced.clear();
        let mut left = by;
        // A move by zero is one frame too: it shows what was asked since the last one, at the
        // same time, and a run started since then counts from here.
        loop {
            let step = left.min(FRAME);
            host.pump_reported_into(step, &mut self.per_frame);
            self.advanced += &self.per_frame;
            left = left.saturating_sub(step);
            if left.is_zero() {
                break;
            }
        }
        let frames = host.sink().submits().saturating_sub(before);
        Ok(ClockAdvance::new(frames))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use flui_protocol::report::Outcome;
    use flui_widgets::Text;

    use super::super::tester::Tester;
    use super::super::window::TestWindow;
    use super::Headless;

    /// A render object the unmounted root did not take with it fails the end's `left_behind`
    /// check, named by the tree that holds it.
    #[test]
    fn a_node_the_unmount_left_in_a_tree_fails_the_end() {
        let connection = Headless::mount(Text::new("Shown"), &TestWindow::default());
        let window = connection.window_id();
        let pipeline = connection
            .host
            .as_ref()
            .and_then(|host| host.ui_runtime().widgets().pipeline_owner())
            .expect("a mounted window has a pipeline");
        pipeline.with_mut(|owner| {
            owner.insert(Box::new(flui_objects::RenderSizedBox::new(
                Some(1.0),
                Some(1.0),
            )));
        });
        let report = Tester::over(connection, window)
            .try_finish()
            .expect_err("the stray render object fails the end");
        let reasons: Vec<&str> = report
            .unpassed
            .iter()
            .map(flui_protocol::report::UnpassedCheck::check)
            .filter(|check| check.name == "left_behind")
            .filter_map(|check| match &check.outcome {
                Outcome::Failed { reason } => Some(reason.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            reasons,
            ["the window's trees hold nodes once the root is unmounted: render objects 1"],
            "{report:?}"
        );
    }

    /// What [`WindowKeeper`] took from the window it is built in.
    #[derive(Default)]
    struct WindowHandles {
        window: Option<flui_view::WindowHandle>,
        background: Option<flui_view::background::Background>,
    }

    /// Keeps the handle of the window it is built in and the application's background work,
    /// so the test closes that window and queues work as the application would.
    #[derive(Clone, flui_view::StatefulView)]
    struct WindowKeeper(Rc<RefCell<WindowHandles>>);

    struct WindowKept;

    impl flui_view::StatefulView for WindowKeeper {
        type State = WindowKept;

        fn create_state(&self, ctx: &dyn flui_view::LifecycleContext) -> Self::State {
            let mut kept = self.0.borrow_mut();
            kept.window = ctx.window();
            kept.background = flui_view::LifecycleContextExt::capability::<
                flui_view::background::BackgroundCapability,
            >(ctx)
            .ok();
            WindowKept
        }
    }

    impl flui_view::ViewState<WindowKeeper> for WindowKept {
        fn build(
            &self,
            _view: &WindowKeeper,
            _ctx: &dyn flui_view::BuildContext,
        ) -> impl flui_view::IntoView {
            Text::new("open")
        }
    }

    /// A mounted [`WindowKeeper`] whose window the application closed while a second window
    /// keeps the runtime running, and what it kept.
    fn closed_while_another_stays_open(
        before_close: impl FnOnce(&mut crate::host::HeadlessHost, &WindowHandles),
    ) -> (Headless<super::ObservedWindow>, Rc<RefCell<WindowHandles>>) {
        let kept = Rc::new(RefCell::new(WindowHandles::default()));
        let mut connection =
            Headless::mount(WindowKeeper(Rc::clone(&kept)), &TestWindow::default());
        let host = connection
            .host
            .as_mut()
            .expect("a mounted window has a host");
        let _other = host.open_window(crate::host::HeadlessWindow::new(10, 10));
        before_close(host, &kept.borrow());
        kept.borrow()
            .window
            .clone()
            .expect("the view was built in a window")
            .request_close()
            .expect("the window is open");
        let _ = host.pump(super::FRAME);
        assert!(
            host.is_closed(host.primary_window()) && host.try_ui_runtime().is_some(),
            "the test's window closed and the runtime runs on for the other"
        );
        (connection, kept)
    }

    /// The application closed the test's window while another of its windows stays open, so
    /// the runtime runs on without the presentation the test drove: the end settles, finds that
    /// window's trees gone and passes, reading nothing of the closed presentation.
    #[test]
    fn a_test_whose_window_the_application_closed_ends_clean_while_another_stays_open() {
        let (connection, _kept) = closed_while_another_stays_open(|_, _| {});
        let window = connection.window_id();
        Tester::over(connection, window)
            .try_finish()
            .expect("the end of a test whose window closed passes");
    }

    /// Work the application left pending fails the end's settle even once the test's window
    /// closed: the settle over the host's own list still waits on it and names it.
    #[test]
    fn work_left_pending_fails_the_settle_of_a_test_whose_window_closed() {
        let mut task = None;
        let (connection, _kept) = closed_while_another_stays_open(|host, kept| {
            host.hold_background();
            let background = kept
                .background
                .as_ref()
                .expect("the host runs background work");
            task = Some(background.compute(|| 1));
        });
        let window = connection.window_id();
        let report = Tester::over(connection, window)
            .try_finish()
            .expect_err("the held work fails the end");
        let settle: Vec<String> = report
            .unpassed
            .iter()
            .map(flui_protocol::report::UnpassedCheck::check)
            .filter(|check| check.name == "settle")
            .filter_map(|check| match &check.outcome {
                Outcome::Failed { reason } => Some(reason.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(
            settle,
            [format!(
                "the application did not settle within {:?}",
                super::SETTLE_LIMIT
            )],
            "{report:?}"
        );
        drop(task);
    }

    /// The counts read each of the window's three trees and its retained scene: a mounted window
    /// holds nodes in all four.
    #[test]
    fn a_mounted_window_counts_nodes_in_each_tree() {
        let connection = Headless::mount(Text::new("Shown"), &TestWindow::default());
        let host = connection
            .host
            .as_ref()
            .expect("a mounted window has a host");
        let counts = crate::scenario::residue::TreeCounts::of(host);
        assert!(
            counts.elements > 0
                && counts.render_objects > 0
                && counts.semantics_nodes > 0
                && counts.scene_nodes > 0,
            "{counts:?}"
        );
    }
}
