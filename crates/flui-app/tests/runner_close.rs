//! The runner's close of a window with content: what the close releases,
//! when it runs and what it leaves behind. Each row runs a whole application
//! with its main window on the headless platform through `flui_app::testing`,
//! where the window renders with the kit's stand-in renderer.

use flui_foundation::sync::CrossThreadMutex;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use flui_app::testing::{HeadlessRun, HeadlessRunHandle, RunExit, StandInRenderer, TeardownStep};
use flui_app::{
    AppConfig, AppHandle, Application, CloseReason, CloseRequestHandler, CloseResponse,
    DeviceRecovery, ExitPolicy, FrameFailureHandler, FrameFailureHandlerFactory, FrameFailureKind,
    request_presentation_close,
};
use flui_foundation::Leaf;
use flui_foundation::PresentationAddress;
use flui_foundation::geometry::Size;
use flui_foundation::{ManualClock, MonotonicClock};
use flui_painting::FontCollection;
use flui_rendering::{
    BoxLayoutContext, PaintContext, parent_data::BoxParentData, traits::RenderBox,
};
use flui_testing::close_conformance::{CloseHost, ClosingApp, assert_keeps_the_close_rules};
use flui_testing::drop_ledger::{DropLedger, DropSentinel};
use flui_view::element::FutureBuilder;
use flui_view::prelude::*;
use flui_view::{CloseGuard, NewWindow, OpenError, OpenState, PendingClose, Windows};

/// The order every loop's teardown runs in.
const TEARDOWN_ORDER: [TeardownStep; 6] = [
    TeardownStep::MainWindow,
    TeardownStep::UiRuntimes,
    TeardownStep::Flush,
    TeardownStep::Services,
    TeardownStep::Execution,
    TeardownStep::NativeResources,
];

/// The exit's budget (ADR-0258 §7) and a second of slack.
const EXIT_BUDGET_AND_SLACK: Duration = Duration::from_secs(7);

/// A face the frame-failure handler registers on a collection. The handler runs
/// in the panicked frame's turn, before the turn decides when the window draws
/// next, as fonts landing from the feed's thread during that frame are there
/// for the same decision.
struct LandingFace {
    fonts: FontCollection,
    face: &'static [u8],
}

/// What the observed tree plants and reports.
#[derive(Clone, Default)]
struct Observed {
    /// A sentinel in the root's state.
    states: DropLedger,
    /// A sentinel in each future the tree's load starts.
    futures: DropLedger,
    /// How many times the root's state was disposed.
    disposed: Rc<Cell<u32>>,
    /// The root's rebuild, once it is mounted.
    rebuild: Rc<RefCell<Option<RebuildHandle>>>,
    /// How many times the leaf under the load painted.
    paints: Arc<std::sync::atomic::AtomicU32>,
    /// The presentation the root's next build closes, and what the close
    /// answered.
    close_from_build: Rc<Cell<Option<PresentationAddress>>>,
    closed_from_build: Rc<RefCell<Vec<bool>>>,
    /// Opens the load's gate: the future completes once this is set.
    gate: Rc<Gate>,
    /// The handle of the root's window, once the root is mounted.
    window: Rc<RefCell<Option<flui_view::WindowHandle>>>,
    /// The presentation's close guard, once the root is mounted.
    guard: Rc<RefCell<Option<CloseGuard>>>,
    /// The device rebuild each frame dropped on a lost device reported.
    device_reports: Arc<CrossThreadMutex<Vec<DeviceRecovery>>>,
    /// Frames a panic dropped, as the frame-failure handler was told.
    frame_panics: Arc<std::sync::atomic::AtomicU32>,
    /// The face the handler registers when the next frame panics.
    lands_in_a_panic: Arc<CrossThreadMutex<Option<LandingFace>>>,
}

impl Observed {
    fn guard(&self) -> CloseGuard {
        self.guard
            .borrow()
            .clone()
            .expect("the root mounted with its window's close guard")
    }

    /// The close recorded on the window's guard and waiting, if one is.
    fn pending(&self) -> Option<PendingClose> {
        self.guard().pending()
    }

    fn schedule_rebuild(&self) {
        self.rebuild
            .borrow()
            .as_ref()
            .expect("the root mounted and kept its rebuild")
            .schedule(RebuildReason::StateChange);
    }
}

/// A load that completes when the test opens it.
#[derive(Default)]
struct Gate {
    open: Cell<bool>,
    waker: RefCell<Option<std::task::Waker>>,
}

impl Gate {
    fn open(&self) {
        self.open.set(true);
        if let Some(waker) = self.waker.borrow_mut().take() {
            waker.wake();
        }
    }
}

/// Waits for its [`Gate`], keeping a sentinel while it lives.
struct GatedLoad {
    gate: Rc<Gate>,
    _sentinel: DropSentinel,
}

impl std::future::Future for GatedLoad {
    type Output = Result<(), ()>;

    fn poll(
        self: std::pin::Pin<&mut Self>,
        ctx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Self::Output> {
        if self.gate.open.get() {
            return std::task::Poll::Ready(Ok(()));
        }
        self.gate.waker.replace(Some(ctx.waker().clone()));
        std::task::Poll::Pending
    }
}

/// A leaf that counts its paints.
#[derive(Clone)]
struct PaintCount {
    paints: Arc<std::sync::atomic::AtomicU32>,
}

#[derive(Debug)]
struct PaintCountBox {
    paints: Arc<std::sync::atomic::AtomicU32>,
}

impl flui_foundation::inspect::Inspect for PaintCountBox {
    fn kind(&self) -> &'static str {
        "PaintCountBox"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for PaintCountBox {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        _ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok(Size::new(40.0, 24.0))
    }

    fn paint(&self, _ctx: &mut PaintContext<'_, Leaf>) {
        self.paints.fetch_add(1, Ordering::SeqCst);
    }
}

impl RenderView for PaintCount {
    type Protocol = flui_rendering::protocol::BoxProtocol;
    type RenderObject = PaintCountBox;

    fn create_render_object(&self, _ctx: &flui_view::RenderObjectContext<'_>) -> PaintCountBox {
        PaintCountBox {
            paints: Arc::clone(&self.paints),
        }
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        _render_object: &mut PaintCountBox,
    ) -> flui_rendering::RenderUpdateImpact {
        // A rebuild repaints, so the leaf counts each frame a rebuild asks for.
        flui_rendering::RenderUpdateImpact::PAINT
    }
}

impl View for PaintCount {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}

/// The root of the observed tree: a state that keeps a sentinel, and under it a
/// load that waits for the test.
#[derive(Clone, StatefulView)]
struct ObservedRoot {
    observed: Observed,
}

struct ObservedRootState {
    observed: Observed,
    _sentinel: DropSentinel,
}

impl StatefulView for ObservedRoot {
    type State = ObservedRootState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        ObservedRootState {
            observed: self.observed.clone(),
            _sentinel: self.observed.states.plant(),
        }
    }
}

impl ViewState<ObservedRoot> for ObservedRootState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.observed.rebuild.replace(Some(ctx.rebuild_handle()));
        self.observed.guard.replace(ctx.close_guard());
        self.observed.window.replace(ctx.window());
    }

    fn build(&self, _view: &ObservedRoot, _ctx: &dyn BuildContext) -> impl IntoView {
        if let Some(address) = self.observed.close_from_build.take() {
            let closed = request_presentation_close(address).is_ok();
            self.observed.closed_from_build.borrow_mut().push(closed);
        }
        let observed = self.observed.clone();
        let paints = Arc::clone(&self.observed.paints);
        FutureBuilder::keyed(
            Some(0_u32),
            Rc::new(move || {
                Box::pin(GatedLoad {
                    gate: Rc::clone(&observed.gate),
                    _sentinel: observed.futures.plant(),
                }) as flui_view::element::BoxedResultFuture<(), ()>
            }),
            Rc::new(move |_, _| {
                PaintCount {
                    paints: Arc::clone(&paints),
                }
                .boxed()
            }),
        )
    }

    fn dispose(&mut self) {
        self.observed.disposed.set(self.observed.disposed.get() + 1);
    }
}

/// What `on_ready` gave the application: its handle and the loop's `Windows`.
type Ready = Rc<RefCell<Option<(AppHandle, Option<Windows>)>>>;

/// An application whose main window holds the observed tree and which exits
/// when its last window closes, with what `configure` adds to its
/// configuration. It hands its control to `ready`.
fn observed_app(
    observed: Observed,
    ready: Ready,
    configure: impl FnOnce(AppConfig) -> AppConfig,
) -> (Application, ObservedRoot) {
    let device_reports = Arc::clone(&observed.device_reports);
    let frame_panics = Arc::clone(&observed.frame_panics);
    let lands_in_a_panic = Arc::clone(&observed.lands_in_a_panic);
    let mut config = AppConfig::new()
        .exit_policy(ExitPolicy::OnLastWindowClosed)
        .frame_failure_handler(FrameFailureHandlerFactory::new(move || {
            let reports = Arc::clone(&device_reports);
            let panics = Arc::clone(&frame_panics);
            let lands_in_a_panic = Arc::clone(&lands_in_a_panic);
            FrameFailureHandler::new(move |report| match report.kind {
                FrameFailureKind::DeviceLost { recovery, .. } => reports.lock().push(recovery),
                FrameFailureKind::CallbackPanic { .. } => {
                    panics.fetch_add(1, Ordering::SeqCst);
                    let landing = lands_in_a_panic.lock().take();
                    if let Some(LandingFace { fonts, face }) = landing {
                        fonts.register_font(face).expect("the face is accepted");
                    }
                }
                _ => {}
            })
        }));
    config = configure(config);
    let root = ObservedRoot { observed };
    let application = Application::new()
        .config(config)
        .on_ready(move |handle, windows| {
            ready.replace(Some((handle.clone(), windows)));
        });
    (application, root)
}

/// A started run of [`observed_app`], its main window up and presented.
struct Started {
    run: HeadlessRunHandle,
    handle: AppHandle,
    /// The loop's capability to open windows.
    windows: Windows,
    window: flui_native::testing::HeadlessHostWindow,
    renderer: StandInRenderer,
    /// What the platform reports, as the operating system does.
    events: flui_native::testing::HeadlessHostEvents,
    /// The run's clock: a test moves it to a deadline instead of sleeping.
    clock: ManualClock,
}

fn start(observed: &Observed) -> Started {
    start_with(observed, None)
}

/// [`start`], with `handler` answering the windows' close requests.
fn start_with(observed: &Observed, handler: Option<CloseRequestHandler>) -> Started {
    start_configured(observed, move |config| match handler {
        Some(handler) => config.close_request_handler(handler),
        None => config,
    })
}

/// [`start`], with what `configure` adds to the configuration.
fn start_configured(
    observed: &Observed,
    configure: impl FnOnce(AppConfig) -> AppConfig,
) -> Started {
    let ready = Rc::new(RefCell::new(None));
    let (application, root) = observed_app(observed.clone(), Rc::clone(&ready), configure);
    let platform = flui_native::testing::HeadlessPlatform::new();
    let events = platform.host_events();
    let clock = ManualClock::new();
    let run = HeadlessRun::start_on_clock(application, root, platform, clock.clone());
    run.run_owner_turn();
    let (handle, opens) = ready.take().expect("on_ready ran during start");
    let opens = opens.expect("the desktop runner hands on_ready the capability");
    let windows = run.open_windows();
    assert_eq!(windows.len(), 1, "the main window opened");
    let window = windows.into_iter().next().expect("one window");
    let renderer = run
        .renderer(&window)
        .expect("the main window renders with a stand-in");
    assert!(renderer.frames_presented() > 0, "the main window presented");
    assert_eq!(observed.states.live(), 1, "the root's state is mounted");
    assert_eq!(observed.futures.live(), 1, "the root's load is pending");
    Started {
        run,
        handle,
        windows: opens,
        window,
        renderer,
        events,
        clock,
    }
}

/// The main window's address, as the application reaches it.
fn main_window_address(started: &Started) -> PresentationAddress {
    let mut request = started
        .handle
        .request_show_main_window()
        .expect("the loop accepts a show request");
    started.run.run_owner_turn();
    request
        .try_result()
        .expect("the show of an open window completes on the next turn")
        .expect("the main window is installed")
}

/// Join `run`, which must return `Ok` within the exit's budget after every
/// teardown step.
fn join_ok(run: HeadlessRunHandle) {
    let started = Instant::now();
    let report = run.join().expect("the run returns Ok");
    let took = started.elapsed();
    assert_eq!(report.exit, RunExit::Returned);
    assert_eq!(report.code(), 0);
    assert_eq!(report.teardown, TEARDOWN_ORDER);
    assert!(
        took < EXIT_BUDGET_AND_SLACK,
        "the exit took {took:?}, past its budget"
    );
}

/// How a test closes the last window.
#[derive(Clone, Copy, Debug)]
enum CloseRoute {
    /// The user closes it, as the window's close button does.
    User,
    /// The application closes it by its address.
    Program,
}

fn close(started: &Started, route: CloseRoute) {
    match route {
        CloseRoute::User => assert!(started.window.simulate_close(), "the window closes"),
        CloseRoute::Program => {
            let address = main_window_address(started);
            request_presentation_close(address).expect("the program's close is accepted");
        }
    }
    started.run.run_owner_turn();
}

/// R4: the last window's close, the user's or the program's, ends the loop,
/// and the run returns `Ok` within the exit's budget after every teardown
/// step.
pub(crate) fn last_window_close_returns_ok_on_both_routes() {
    for route in [CloseRoute::User, CloseRoute::Program] {
        let observed = Observed::default();
        let started = start(&observed);
        close(&started, route);
        assert!(
            !started.run.is_running(),
            "{route:?}: the last window's close quit the platform"
        );
        join_ok(started.run);
    }
}

/// R1: the runner's close of the last window releases what its UI runtime
/// holds, before the exit's own teardown runs: the state is disposed and
/// dropped, its load is dropped and the window's renderer is released.
pub(crate) fn last_window_close_releases_the_runtime_through_the_runner() {
    let observed = Observed::default();
    let started = start(&observed);
    close(&started, CloseRoute::User);

    assert_eq!(observed.disposed.get(), 1, "the root's state was disposed");
    assert_eq!(observed.states.live(), 0, "the root's state was dropped");
    assert_eq!(observed.futures.live(), 0, "the pending load was dropped");
    assert!(
        started.renderer.is_released(),
        "the window's renderer was released"
    );
    join_ok(started.run);
}

/// R2: a load still pending when its window closes is dropped once, and
/// its completion never comes.
pub(crate) fn closing_with_a_pending_load_retires_the_future_once() {
    let observed = Observed::default();
    let started = start(&observed);
    close(&started, CloseRoute::User);

    assert_eq!(observed.futures.planted(), 1, "the load started once");
    assert_eq!(observed.futures.live(), 0, "the load was dropped");
    join_ok(started.run);
    assert_eq!(
        observed.futures.planted(),
        1,
        "no load started after the close"
    );
}

/// R16: a load that completes after its window closed asks for no frame:
/// nothing renders and the run still ends as an ordinary close does.
pub(crate) fn a_late_completion_after_close_requests_no_frame() {
    let observed = Observed::default();
    let started = start(&observed);
    let frames = started.renderer.frames_presented();
    close(&started, CloseRoute::User);

    observed.gate.open();
    started.run.run_owner_turn();
    assert_eq!(
        started.renderer.frames_presented(),
        frames,
        "the late completion rendered a frame"
    );
    join_ok(started.run);
}

/// R18: a second close of a window already closing tears it down once.
pub(crate) fn a_second_close_request_tears_down_once() {
    let observed = Observed::default();
    let started = start(&observed);
    let address = main_window_address(&started);
    request_presentation_close(address).expect("the first close is accepted");
    let second = request_presentation_close(address);
    assert!(
        second.is_err(),
        "the second close found the presentation closed: {second:?}"
    );
    // The user closes it too, after the program did.
    let _ = started.window.simulate_close();
    started.run.run_owner_turn();

    assert_eq!(
        observed.disposed.get(),
        1,
        "the root's state was disposed once"
    );
    assert_eq!(observed.states.live(), 0);
    join_ok(started.run);
}

/// R15: a close the application asks for while its window builds a frame
/// runs once, after the frame, and ends the loop on the turn it ran in.
pub(crate) fn close_requested_inside_a_frame_runs_once_on_the_next_turn() {
    let observed = Observed::default();
    let started = start(&observed);
    let address = main_window_address(&started);
    observed.close_from_build.set(Some(address));
    observed.schedule_rebuild();
    started.run.run_owner_turn();
    started.run.run_owner_turn();

    assert_eq!(
        *observed.closed_from_build.borrow(),
        [true],
        "the build asked for the close once, and it was accepted"
    );
    assert_eq!(
        observed.disposed.get(),
        1,
        "the root's state was disposed once"
    );
    assert!(!started.run.is_running(), "the close ended the loop");
    join_ok(started.run);
}

/// R10: a dropped frame is retried at its retry deadline, not at once and
/// not never: the runner asks its loop to wake at that instant, after now,
/// and a turn before it retries nothing.
pub(crate) fn the_runner_sleeps_until_the_failure_retry_deadline() {
    let observed = Observed::default();
    let started = start(&observed);
    assert_eq!(
        started.run.wake_deadline(),
        None,
        "an idle loop sleeps until an event"
    );
    // A panic that escapes the frame's pipeline segment drops the frame and reports it: a
    // `tracing` subscriber that panics as the paint pass opens. A render object's paint panic
    // drops no frame (ADR-0478).
    flui_rendering::testing::unwind::panics_once_under(
        flui_rendering::testing::unwind::Trigger::SpanOpens("paint"),
        || {
            observed.schedule_rebuild();
            started.run.run_owner_turn();
        },
    );
    let failed_at = started.clock.now();
    let presented = started.renderer.frames_presented();

    let deadline = started
        .run
        .wake_deadline()
        .expect("a dropped frame asks the loop to wake for its retry");
    assert!(
        deadline > failed_at,
        "the retry is due at once, so the loop would spin: {:?} before the failure",
        failed_at.saturating_duration_since(deadline)
    );
    started.run.run_owner_turn();
    assert_eq!(
        started.renderer.frames_presented(),
        presented,
        "a turn before the retry deadline retried the frame"
    );
    join_ok(started.run);
}

/// R20: a device lost on the frame the window closes on does not hold up
/// the exit, even when its rebuild keeps failing: the close the frame asked
/// for runs after it, and the loop ends.
pub(crate) fn device_loss_on_the_closing_frame_still_exits_ok() {
    let observed = Observed::default();
    let started = start(&observed);
    let address = main_window_address(&started);
    started.renderer.lose_device();
    started.renderer.fail_recoveries(u32::MAX);
    observed.close_from_build.set(Some(address));
    observed.schedule_rebuild();
    started.run.run_owner_turn();

    assert_eq!(*observed.closed_from_build.borrow(), [true]);
    assert!(!started.run.is_running(), "the close ended the loop");
    assert!(started.renderer.is_released());
    join_ok(started.run);
}

/// How the application refuses a close in a veto row.
#[derive(Clone, Copy, Debug)]
enum Veto {
    /// The close-request handler answers `KeepOpen`.
    Handler,
    /// A widget holds the window's close guard.
    Hold,
}

/// A handler that keeps the window open for `refused`, and lets every other
/// close through.
fn keep_open_for(refused: CloseReason) -> CloseRequestHandler {
    CloseRequestHandler::new(move |request| {
        if request.reason() == refused {
            CloseResponse::KeepOpen
        } else {
            CloseResponse::Close
        }
    })
}

/// Run owner turns until the loop ends, at most `turns` of them.
fn turn_until_stopped(run: &HeadlessRunHandle, turns: usize) {
    for _ in 0..turns {
        if !run.is_running() {
            return;
        }
        run.run_owner_turn();
    }
}

/// Everything the window's tree holds is still alive and nothing was
/// disposed.
fn assert_nothing_disposed(observed: &Observed, started: &Started, case: &str) {
    assert!(started.run.is_running(), "{case}: the loop still runs");
    assert_eq!(observed.disposed.get(), 0, "{case}: nothing was disposed");
    assert_eq!(observed.states.live(), 1, "{case}: the state is alive");
    assert_eq!(observed.futures.live(), 1, "{case}: the load is alive");
    assert!(
        !started.renderer.is_released(),
        "{case}: the renderer is still the window's"
    );
}

/// R23: a close the application refuses, by its handler or by a hold,
/// disposes nothing and is recorded for the user's reason; carrying the
/// record out closes the window and ends the loop.
pub(crate) fn a_vetoed_close_disposes_nothing() {
    for veto in [Veto::Handler, Veto::Hold] {
        let observed = Observed::default();
        let handler = matches!(veto, Veto::Handler).then(|| keep_open_for(CloseReason::User));
        let started = start_with(&observed, handler);
        let hold = matches!(veto, Veto::Hold).then(|| observed.guard().hold());

        let _ = started.window.simulate_close();
        started.run.run_owner_turn();
        assert_nothing_disposed(&observed, &started, &format!("{veto:?}"));
        let pending = observed.pending().expect("the refused close is recorded");
        assert_eq!(pending.reason(), CloseReason::User, "{veto:?}");

        match hold {
            Some(hold) => drop(hold),
            None => pending
                .discard_and_close()
                .expect("the record is the current one"),
        }
        turn_until_stopped(&started.run, 4);
        assert!(
            !started.run.is_running(),
            "{veto:?}: the recorded close ran and ended the loop"
        );
        assert_eq!(observed.disposed.get(), 1, "{veto:?}: disposed once");
        join_ok(started.run);
    }
}

/// A thread that runs no loop asks to close a window the loop thread runs:
/// it is answered `NoHostedRuntime`, and the window stays open until the
/// loop thread closes it.
pub(crate) fn a_close_from_a_thread_without_a_loop_is_refused() {
    let observed = Observed::default();
    let started = start(&observed);
    let address = main_window_address(&started);

    let answered = std::thread::spawn(move || request_presentation_close(address))
        .join()
        .expect("the request does not panic");
    assert_eq!(
        answered,
        Err(flui_app::PresentationCloseError::NoHostedRuntime)
    );
    started.run.run_owner_turn();
    assert!(started.run.is_running(), "the window stayed open");
    assert_eq!(observed.disposed.get(), 0, "nothing was disposed");

    close(&started, CloseRoute::Program);
    turn_until_stopped(&started.run, 4);
    join_ok(started.run);
}

/// A handler that closes its own window from inside its answer re-enters
/// the close-request router while the router is asking it: the window closes
/// once, the tree is disposed once and the loop ends. The handler finds its
/// window's address in an `Rc<Cell<_>>` the test fills after the start.
pub(crate) fn a_handler_that_closes_its_own_window_closes_it_once() {
    let observed = Observed::default();
    let own_window: Rc<Cell<Option<PresentationAddress>>> = Rc::default();
    let closed_inside: Rc<RefCell<Vec<bool>>> = Rc::default();
    let handler = {
        let (own_window, closed_inside) = (Rc::clone(&own_window), Rc::clone(&closed_inside));
        CloseRequestHandler::new(move |_| {
            if let Some(address) = own_window.get() {
                closed_inside
                    .borrow_mut()
                    .push(request_presentation_close(address).is_ok());
            }
            CloseResponse::Close
        })
    };
    let started = start_with(&observed, Some(handler));
    own_window.set(Some(main_window_address(&started)));

    let _ = started.window.simulate_close();
    turn_until_stopped(&started.run, 4);

    assert_eq!(
        *closed_inside.borrow(),
        [true],
        "the handler was asked once and its close was accepted"
    );
    assert!(
        !started.run.is_running(),
        "the window's close ended the loop"
    );
    assert_eq!(observed.disposed.get(), 1, "disposed once");
    join_ok(started.run);
}

/// A memory receiver with owner-thread state: its own count in a `Cell` and
/// a log it shares by `Rc`, neither `Send` nor `Sync`, which a receiver
/// reclaimed on the owner thread alone does not need. It reports each
/// reclaim, with its count so far, to `log`.
struct CountingReceiver {
    reclaimed: Cell<u32>,
    log: Rc<RefCell<Vec<(u32, flui_foundation::memory::MemoryPressureLevel)>>>,
}

impl flui_foundation::memory::ReclaimMemory for CountingReceiver {
    fn reclaim(&self, level: flui_foundation::memory::MemoryPressureLevel) {
        self.reclaimed.set(self.reclaimed.get() + 1);
        self.log.borrow_mut().push((self.reclaimed.get(), level));
    }
}

/// The application's memory receiver is reclaimed once per memory-pressure
/// notice, at the notice's level, and its state is its own.
pub(crate) fn an_owner_thread_memory_receiver_is_reclaimed_per_notice() {
    use flui_foundation::memory::MemoryPressureLevel;

    let observed = Observed::default();
    let log = Rc::new(RefCell::new(Vec::new()));
    let receiver = CountingReceiver {
        reclaimed: Cell::new(0),
        log: Rc::clone(&log),
    };
    let started = start_configured(&observed, move |config| config.memory_reclaim(receiver));

    for level in [MemoryPressureLevel::Moderate, MemoryPressureLevel::Critical] {
        started
            .events
            .notice(flui_platform::SystemNotice::MemoryPressure(level));
        started.run.run_owner_turn();
    }

    assert_eq!(
        *log.borrow(),
        [
            (1, MemoryPressureLevel::Moderate),
            (2, MemoryPressureLevel::Critical)
        ]
    );
    close(&started, CloseRoute::User);
    join_ok(started.run);
}

/// Who asks the application to quit.
#[derive(Clone, Copy, Debug)]
enum QuitFrom {
    /// Its own code, through `AppHandle::request_quit`.
    Application,
    /// The user, through the platform, as AppKit's Quit in the Dock does.
    Platform,
}

/// Ask the run to quit from `from`. The platform's quit keeps the platform
/// running: the application asks its presentations on its next turn.
fn ask_quit(started: &Started, from: QuitFrom) {
    match from {
        QuitFrom::Application => started.handle.request_quit().expect("the quit is accepted"),
        QuitFrom::Platform => assert_eq!(
            started.events.quit(),
            flui_native::QuitAnswer::KeepRunning,
            "the application asks its windows before the platform quits"
        ),
    }
}

/// A quit nothing refuses ends the loop, whoever asked for it.
pub(crate) fn a_quit_nothing_refuses_ends_the_loop() {
    for from in [QuitFrom::Application, QuitFrom::Platform] {
        let observed = Observed::default();
        let started = start(&observed);
        ask_quit(&started, from);
        turn_until_stopped(&started.run, 4);
        assert!(!started.run.is_running(), "{from:?}: the quit went ahead");
        assert_eq!(observed.disposed.get(), 1, "{from:?}: disposed once");
        join_ok(started.run);
    }
}

/// A quit a hold or the handler refuses is deferred, disposes nothing and is
/// recorded as the program's, whether the application or the user through
/// the platform asked for it; once the record is carried out the quit goes
/// ahead without asking again.
///
/// Red-check: let the platform's quit close the windows at once, past their handlers, and the
/// platform row disposes the tree.
/// ```diff
/// src/app/application_control.rs
/// -        match self.handle().request_quit() {
/// +        match self.quit_now() {
/// ```
/// The handler counts in a `Cell` it shares by `Rc`: a handler stays on the owner thread, so it
/// takes owner-thread state.
pub(crate) fn a_refused_quit_waits_for_the_record_then_exits() {
    let cases = [Veto::Handler, Veto::Hold]
        .into_iter()
        .flat_map(|veto| [QuitFrom::Application, QuitFrom::Platform].map(|from| (veto, from)));
    for (veto, from) in cases {
        let observed = Observed::default();
        let asked = Rc::new(Cell::new(0_usize));
        let counted = Rc::clone(&asked);
        let handler = matches!(veto, Veto::Handler).then(|| {
            CloseRequestHandler::new(move |request| {
                if request.reason() == CloseReason::Program {
                    counted.set(counted.get() + 1);
                    CloseResponse::KeepOpen
                } else {
                    CloseResponse::Close
                }
            })
        });
        let started = start_with(&observed, handler);
        let hold = matches!(veto, Veto::Hold).then(|| observed.guard().hold());

        ask_quit(&started, from);
        started.run.run_owner_turn();
        started.run.run_owner_turn();
        assert_nothing_disposed(&observed, &started, &format!("{veto:?} {from:?}"));
        let pending = observed.pending().expect("the refused quit is recorded");
        assert_eq!(pending.reason(), CloseReason::Program, "{veto:?} {from:?}");

        match hold {
            Some(hold) => drop(hold),
            None => pending
                .discard_and_close()
                .expect("the record is the current one"),
        }
        turn_until_stopped(&started.run, 4);
        assert!(
            !started.run.is_running(),
            "{veto:?}: the deferred quit went ahead"
        );
        if matches!(veto, Veto::Handler) {
            assert_eq!(asked.get(), 1, "the handler was not asked again");
        }
        join_ok(started.run);
    }
}

/// A quit is cancelled when the window stays open: by its recorded close
/// resolved with `stay_open`, or by a handler that panicked and so recorded
/// nothing. The application keeps running and accepts work, whoever asked
/// for the quit.
pub(crate) fn a_quit_the_window_stays_open_for_is_cancelled() {
    let cases = [false, true]
        .into_iter()
        .flat_map(|panics| [QuitFrom::Application, QuitFrom::Platform].map(|from| (panics, from)));
    for (panics, from) in cases {
        let observed = Observed::default();
        let handler = CloseRequestHandler::new(move |request| {
            if request.reason() != CloseReason::Program {
                return CloseResponse::Close;
            }
            assert!(!panics, "deliberate handler panic under test");
            CloseResponse::KeepOpen
        });
        let started = start_with(&observed, Some(handler));

        ask_quit(&started, from);
        started.run.run_owner_turn();
        if let Some(pending) = observed.pending() {
            assert!(!panics, "a panic recorded a close");
            pending.stay_open().expect("the record is the current one");
        } else {
            assert!(panics, "a kept-open quit was not recorded");
        }
        for _ in 0..3 {
            started.run.run_owner_turn();
        }
        assert_nothing_disposed(&observed, &started, &format!("panics={panics}"));
        // The cancelled quit fenced nothing: a show request is still served.
        main_window_address(&started);

        close(&started, CloseRoute::User);
        assert!(!started.run.is_running(), "panics={panics}");
        join_ok(started.run);
    }
}

/// Move the run's clock to `deadline` and run the turn a native loop runs
/// when its wake deadline is due: it asks every window for a frame.
fn wake_at(started: &Started, deadline: Instant) {
    pass_to(&started.clock, deadline);
    flui_platform::PlatformWindow::request_redraw(&started.window);
    started.run.run_owner_turn_at(started.clock.now());
}

/// Move `clock` forward to `deadline`, as a loop's wait for it would.
fn pass_to(clock: &ManualClock, deadline: Instant) {
    clock.advance(deadline.saturating_duration_since(clock.now()));
}

/// The device rebuilds the dropped frames of `observed` reported, in order.
fn device_reports(observed: &Observed) -> Vec<DeviceRecovery> {
    observed.device_reports.lock().clone()
}

/// A close the application asks for through its window's handle is the
/// owner's close (ADR-0446): refused by the handler or by a hold, it
/// disposes nothing and is recorded for `CloseReason::Owner`. A quit asked
/// after it still asks the window as the program's close and waits on that
/// record; keeping the window open for its owner neither cancels nor carries
/// out the quit, which goes ahead once its own record is carried out.
///
/// Red-check: ask the handle's close as `CloseReason::Program` in the window queue; the record
/// reads `Program`.
/// ```diff
/// src/app/window_control.rs
/// -        if self.router.consult(self.address, CloseReason::from(asker)) != CloseResponse::Close {
/// +        let _ = asker;
/// +        if self.router.consult(self.address, CloseReason::Program) != CloseResponse::Close {
/// ```
pub(crate) fn a_handle_close_is_the_owners_and_holds_no_quit() {
    for veto in [Veto::Handler, Veto::Hold] {
        let observed = Observed::default();
        let asked = Rc::new(RefCell::new(Vec::new()));
        let counted = Rc::clone(&asked);
        let handler = matches!(veto, Veto::Handler).then(|| {
            CloseRequestHandler::new(move |request| {
                counted.borrow_mut().push(request.reason());
                CloseResponse::KeepOpen
            })
        });
        let started = start_with(&observed, handler);
        let hold = matches!(veto, Veto::Hold).then(|| observed.guard().hold());
        let pending_reason = || observed.pending().map(|pending| pending.reason());

        observed
            .window
            .borrow()
            .as_ref()
            .expect("the root mounted with its window's handle")
            .request_close()
            .expect("the window is open");
        started.run.run_owner_turn();
        started.run.run_owner_turn();
        assert_nothing_disposed(&observed, &started, &format!("{veto:?}"));
        assert_eq!(
            pending_reason(),
            Some(CloseReason::Owner),
            "{veto:?}: recorded as the owner's close"
        );

        ask_quit(&started, QuitFrom::Application);
        started.run.run_owner_turn();
        started.run.run_owner_turn();
        assert_nothing_disposed(&observed, &started, &format!("{veto:?} quit"));
        if matches!(veto, Veto::Handler) {
            assert_eq!(
                *asked.borrow(),
                [CloseReason::Owner, CloseReason::Program],
                "the quit asked the window for itself"
            );
        }

        observed
            .pending()
            .expect("the owner's close waits")
            .stay_open()
            .expect("the record is the current one");
        for _ in 0..3 {
            started.run.run_owner_turn();
        }
        assert_nothing_disposed(&observed, &started, &format!("{veto:?} kept open"));
        assert_eq!(
            pending_reason(),
            Some(CloseReason::Program),
            "{veto:?}: the quit's own record still waits"
        );

        match hold {
            Some(hold) => drop(hold),
            None => observed
                .pending()
                .expect("the quit's close waits")
                .discard_and_close()
                .expect("the record is the current one"),
        }
        turn_until_stopped(&started.run, 4);
        assert!(
            !started.run.is_running(),
            "{veto:?}: the deferred quit went ahead"
        );
        join_ok(started.run);
    }
}

/// A close asked through the handle as the user's (a drawn close button) is
/// put to the close-request handler as `CloseReason::User` by the runner's
/// window queue, and a refusal is recorded as the user's close.
///
/// Red-check: consult every queued close as `CloseReason::Owner` in the window queue; the handler
/// hears `Owner`.
/// ```diff
/// src/app/window_control.rs
/// -        if self.router.consult(self.address, CloseReason::from(asker)) != CloseResponse::Close {
/// +        let _ = asker;
/// +        if self.router.consult(self.address, CloseReason::Owner) != CloseResponse::Close {
/// ```
pub(crate) fn a_handle_close_the_user_pressed_is_the_users() {
    let observed = Observed::default();
    let asked = Rc::new(RefCell::new(Vec::new()));
    let counted = Rc::clone(&asked);
    let handler = CloseRequestHandler::new(move |request| {
        counted.borrow_mut().push(request.reason());
        CloseResponse::KeepOpen
    });
    let started = start_with(&observed, Some(handler));

    observed
        .window
        .borrow()
        .as_ref()
        .expect("the root mounted with its window's handle")
        .request_user_close()
        .expect("the window is open");
    started.run.run_owner_turn();
    started.run.run_owner_turn();
    assert_nothing_disposed(&observed, &started, "user close");
    assert_eq!(*asked.borrow(), [CloseReason::User], "asked as the user");
    assert_eq!(
        observed.pending().map(|pending| pending.reason()),
        Some(CloseReason::User),
        "recorded as the user's close"
    );
    ask_quit(&started, QuitFrom::Application);
    turn_until_stopped(&started.run, 6);
    join_ok(started.run);
}

/// R21: a lost device whose rebuild keeps failing is rebuilt on its backoff,
/// not at once: the turn that lost it tries one rebuild, reports the failed
/// rebuild with the dropped frame, and asks its loop to wake later instead of
/// running frames until the device comes back.
pub(crate) fn a_lost_device_waits_out_its_rebuild_backoff() {
    let observed = Observed::default();
    let started = start(&observed);
    started.renderer.lose_device();
    started.renderer.fail_recoveries(u32::MAX);
    observed.schedule_rebuild();
    started.run.run_owner_turn();
    let lost_at = started.clock.now();

    assert_eq!(started.renderer.recovery_attempts(), 1, "one rebuild ran");
    assert_eq!(
        device_reports(&observed).last(),
        Some(&DeviceRecovery::Failed { attempts: 1 }),
        "the dropped frame carries the failed rebuild"
    );
    let deadline = started
        .run
        .wake_deadline()
        .expect("the loop wakes for the next rebuild");
    assert!(deadline > lost_at, "the next rebuild is due at once");
    started.run.run_owner_turn();
    assert_eq!(
        started.renderer.recovery_attempts(),
        1,
        "a turn before the deadline rebuilt the device again"
    );
    // The loop's deadlines, the rebuild's among them, lead to the next one.
    let mut deadline = deadline;
    for _ in 0..8 {
        wake_at(&started, deadline);
        if started.renderer.recovery_attempts() > 1 {
            break;
        }
        deadline = started
            .run
            .wake_deadline()
            .expect("the loop still wakes for the next rebuild");
    }
    assert_eq!(
        started.renderer.recovery_attempts(),
        2,
        "the next rebuild ran at its deadline"
    );
    join_ok_after_close(started);
}

/// R22: a rebuild that keeps failing at the backoff's ceiling is given up,
/// reported once, and tried no more; the application's
/// `AppHandle::retry_render_device` replaces it with a device probed in
/// fresh instances (ADR-0305 §8), and the window renders
/// again.
pub(crate) fn a_given_up_device_renders_again_when_the_application_asks() {
    let observed = Observed::default();
    let started = start(&observed);
    started.renderer.lose_device();
    started.renderer.fail_recoveries(u32::MAX);
    observed.schedule_rebuild();
    started.run.run_owner_turn();

    // The loop as a desktop runs it: each turn waits for the deadline the
    // previous one asked to wake at.
    let given_up_by = started.clock.now() + Duration::from_secs(30);
    let mut turns = 0_u32;
    let given_up = |observed: &Observed| {
        device_reports(observed)
            .iter()
            .any(|recovery| recovery.is_abandoned())
    };
    while !given_up(&observed) {
        turns += 1;
        assert!(
            started.clock.now() < given_up_by && turns <= 256,
            "the rebuild was never given up"
        );
        let deadline = started
            .run
            .wake_deadline()
            .expect("a rebuild not given up asks the loop to wake for the next");
        wake_at(&started, deadline);
    }
    let attempts = started.renderer.recovery_attempts();
    assert_eq!(
        device_reports(&observed).last(),
        Some(&DeviceRecovery::Abandoned { attempts }),
        "giving up is reported with every failed rebuild counted"
    );

    // Past the ceiling's interval, the given-up device is left alone.
    wake_at(&started, started.clock.now() + Duration::from_millis(1_100));
    observed.schedule_rebuild();
    started.run.run_owner_turn();
    assert_eq!(started.renderer.recovery_attempts(), attempts);
    assert_eq!(
        device_reports(&observed)
            .iter()
            .filter(|recovery| recovery.is_abandoned())
            .count(),
        1,
        "giving up is reported once"
    );

    started.renderer.fail_recoveries(0);
    let presented = started.renderer.frames_presented();
    started
        .handle
        .retry_render_device()
        .expect("the loop accepts the request");
    started.run.run_owner_turn();
    assert_eq!(
        started.renderer.recovery_attempts(),
        attempts,
        "the retry adopts a probed device instead of rebuilding in place"
    );
    assert_eq!(started.renderer.device_adoptions(), 1);
    assert!(
        started.renderer.frames_presented() > presented,
        "the rebuilt device shows the window again"
    );
    join_ok_after_close(started);
}

/// The application's handle reports the device its windows draw on, from
/// any thread: none while the device is lost, the adapter the rebuild
/// answered on once it is back, and none once the application shut down.
pub(crate) fn the_handle_reports_the_device_the_windows_draw_on() {
    let observed = Observed::default();
    let started = start(&observed);
    let handle = started.handle.clone();
    let first = std::thread::spawn(move || handle.device_report())
        .join()
        .expect("the handle answers off the owner's thread")
        .expect("the first window placed a device");
    assert_ne!(first.adapter, "rebuilt adapter");

    started.renderer.name_adapter("rebuilt adapter");
    started.renderer.fail_recoveries(1);
    started.renderer.lose_device();
    observed.schedule_rebuild();
    started.run.run_owner_turn();
    assert!(
        !device_reports(&observed).is_empty(),
        "the window met the lost device"
    );
    assert_eq!(
        started.handle.device_report(),
        None,
        "no device draws while it is lost"
    );

    let deadline = started
        .run
        .wake_deadline()
        .expect("the failed rebuild asks to be woken for the next");
    wake_at(&started, deadline);
    let rebuilt = started
        .handle
        .device_report()
        .expect("the rebuilt device reports");
    assert_eq!(rebuilt.adapter, "rebuilt adapter");
    assert_eq!(
        (rebuilt.backend, rebuilt.kind, &rebuilt.reduced_limits),
        (first.backend, first.kind, &first.reduced_limits),
        "only the adapter moved"
    );

    let handle = started.handle.clone();
    join_ok_after_close(started);
    assert_eq!(
        handle.device_report(),
        None,
        "a closed application draws on nothing"
    );
}

/// Close the last window and join the run.
/// Every window of a run draws on the run's one device (ADR-0305): a lost
/// device fails the frames of both windows, one rebuild brings it back for
/// both, and both draw again.
pub(crate) fn two_windows_draw_on_one_device() {
    let main = Observed::default();
    let secondary = Observed::default();
    let ready = Rc::new(RefCell::new(None));
    let ready_slot = Rc::clone(&ready);
    let opened = secondary.clone();
    let (application, root) = observed_app(main.clone(), Rc::clone(&ready), |config| config);
    let application = application.on_ready(move |handle, windows| {
        ready_slot.replace(Some((handle.clone(), None)));
        windows
            .expect("the desktop runner hands on_ready the capability")
            .open(NewWindow::new(), ObservedRoot { observed: opened })
            .expect("the runner admits the open")
            .detach();
    });
    let clock = ManualClock::new();
    let run = HeadlessRun::start_on_clock(
        application,
        root,
        flui_native::testing::HeadlessPlatform::new(),
        clock.clone(),
    );
    run.run_owner_turn();
    run.run_owner_turn();
    let windows = run.open_windows();
    assert_eq!(windows.len(), 2, "both windows are open");
    let renderers: Vec<StandInRenderer> = windows
        .iter()
        .map(|window| run.renderer(window).expect("each window renders"))
        .collect();
    let presented = |renderers: &[StandInRenderer]| -> Vec<u64> {
        renderers
            .iter()
            .map(StandInRenderer::frames_presented)
            .collect()
    };
    assert!(
        presented(&renderers).iter().all(|frames| *frames > 0),
        "both windows presented"
    );

    // One window's device is the other's: losing it fails both windows' frames.
    renderers[0].fail_recoveries(u32::MAX);
    renderers[0].lose_device();
    let before = presented(&renderers);
    main.schedule_rebuild();
    secondary.schedule_rebuild();
    for window in &windows {
        flui_platform::PlatformWindow::request_redraw(window);
    }
    run.run_owner_turn();
    assert_eq!(
        presented(&renderers),
        before,
        "neither window presents on the lost device"
    );
    let attempts = renderers[1].recovery_attempts();
    assert!(attempts > 0, "the second window's frame saw the loss");
    assert_eq!(
        renderers[0].recovery_attempts(),
        attempts,
        "both windows count the same rebuilds"
    );

    // The loop as a desktop runs it: each turn waits for the deadline the
    // previous one asked to wake at. The next rebuild, at its deadline,
    // brings the device back for both windows, and both draw again.
    renderers[1].fail_recoveries(0);
    let drawn = |renderers: &[StandInRenderer]| {
        presented(renderers)
            .iter()
            .zip(&before)
            .all(|(now, before)| now > before)
    };
    let mut turns = 0;
    while !drawn(&renderers) {
        turns += 1;
        assert!(
            turns <= 16,
            "the windows never drew again: {before:?} -> {:?}",
            presented(&renderers)
        );
        let deadline = run
            .wake_deadline()
            .expect("the loop wakes for the rebuild and the dropped frames");
        pass_to(&clock, deadline);
        for window in &windows {
            flui_platform::PlatformWindow::request_redraw(window);
        }
        run.run_owner_turn_at(clock.now());
    }
    assert_eq!(
        renderers[0].recovery_attempts(),
        attempts + 1,
        "one rebuild served both windows"
    );

    for window in &windows {
        assert!(window.simulate_close(), "the window closes");
        run.run_owner_turn();
    }
    assert!(!run.is_running(), "closing both windows ended the loop");
    join_ok(run);
}

/// A panic in the renderer reaches the application's frame-failure handler
/// as the frame's failure, and the window draws again after it.
pub(crate) fn a_panicking_frame_is_reported_and_the_window_draws_again() {
    let observed = Observed::default();
    let started = start(&observed);
    let presented = started.renderer.frames_presented();
    // A renderer that panics on this frame and on the next ones: a retry
    // would panic again.
    started.renderer.panic_in_next_frames(8);
    observed.schedule_rebuild();
    started.run.run_owner_turn();
    assert_eq!(
        observed.frame_panics.load(Ordering::SeqCst),
        1,
        "the renderer's panic was reported to the frame-failure handler after its frame"
    );
    let paints = observed.paints.load(Ordering::SeqCst);
    assert_eq!(
        started.run.wake_deadline(),
        None,
        "no retry of the panicked frame is armed"
    );
    // A frame the window is asked for with nothing changed does not draw the
    // panicked one again.
    let now = started.clock.now();
    wake_at(&started, now + Duration::from_millis(20));
    assert_eq!(
        observed.frame_panics.load(Ordering::SeqCst),
        1,
        "the panic was reported once, and its frame not retried into the same panic"
    );
    assert_eq!(
        observed.paints.load(Ordering::SeqCst),
        paints,
        "a panicked frame repaints nothing on its own"
    );
    started.renderer.panic_in_next_frames(0);
    observed.schedule_rebuild();
    started.run.run_owner_turn();
    assert!(
        started.renderer.frames_presented() > presented,
        "the window's next change drew again after the panic"
    );
    join_ok_after_close(started);
}

/// Fonts that land in the turn of a panicked frame leave the window with work
/// that frame did not show, so its next frame waits for a deadline within one
/// display period (ADR-0353 §4). A change made before that deadline draws in
/// its frame, and a change made after it draws in a frame of its own.
///
/// Fails if the turn at the deadline leaves the window asking for no further
/// frame, or arms the deadline again. That the landed face reaches the text
/// is not read here: the tree holds none.
pub(crate) fn fonts_landing_in_a_panicked_frame_leave_the_next_change_to_draw() {
    const FACES: [&[u8]; 2] = [
        include_bytes!("../../flui-painting/assets/fonts/probe-sans-400.ttf"),
        include_bytes!("../../flui-painting/assets/fonts/probe-mono-600.ttf"),
    ];
    // Each case lands a face of its own: a thread's runs share one collection.
    for (change_before_the_deadline, face) in [true, false].into_iter().zip(FACES) {
        let case = format!("change_before_the_deadline={change_before_the_deadline}");
        let observed = Observed::default();
        let started = start(&observed);
        let presented = started.renderer.frames_presented();
        observed.lands_in_a_panic.lock().replace(LandingFace {
            fonts: started.run.font_collection(),
            face,
        });
        started.renderer.panic_in_next_frames(8);
        observed.schedule_rebuild();
        started.run.run_owner_turn();
        assert_eq!(
            observed.frame_panics.load(Ordering::SeqCst),
            1,
            "{case}: the frame panicked, and the face landed in its turn"
        );
        let deadline = started
            .run
            .wake_deadline()
            .expect("the work the panicked frame left waits for a deadline");
        assert!(
            deadline <= started.clock.now() + Duration::from_millis(17),
            "{case}: the wait is within one display period"
        );
        if change_before_the_deadline {
            started.renderer.panic_in_next_frames(0);
            observed.schedule_rebuild();
        }
        wake_at(&started, deadline);
        assert_eq!(
            started.run.wake_deadline(),
            None,
            "{case}: the frame at the deadline left nothing to wake for"
        );
        if !change_before_the_deadline {
            // The renderer still panics here, so a frame drawn again would count.
            assert_eq!(
                observed.frame_panics.load(Ordering::SeqCst),
                1,
                "{case}: that frame did not draw the panicked one again"
            );
            started.renderer.panic_in_next_frames(0);
            observed.schedule_rebuild();
            started.run.run_owner_turn();
        }
        assert!(
            started.renderer.frames_presented() > presented,
            "{case}: the window's next change drew after the panic"
        );
        join_ok_after_close(started);
    }
}

/// A window whose surface the run's GPU cannot draw to fails to open with
/// a renderer error, instead of opening blank.
pub(crate) fn a_window_the_gpu_refuses_does_not_open() {
    let observed = Observed::default();
    let started = start(&observed);
    started.renderer.refuse_next_window();
    let opened = started
        .windows
        .open(
            NewWindow::new(),
            ObservedRoot {
                observed: Observed::default(),
            },
        )
        .expect("the window is admitted");
    for _ in 0..4 {
        started.run.run_owner_turn();
    }
    let state = opened.state();
    assert!(
        matches!(state, OpenState::Failed(OpenError::Renderer(_))),
        "{state:?}"
    );
    assert_eq!(
        started.run.open_windows().len(),
        1,
        "only the main window is open"
    );
    join_ok_after_close(started);
}

/// A window resized past what the device can draw shows nothing at that
/// size without retrying it every frame, and draws again at a size the
/// device takes.
pub(crate) fn a_window_past_the_device_limit_waits_for_a_size_it_takes() {
    let observed = Observed::default();
    let started = start(&observed);
    let presented = started.renderer.frames_presented();
    started.renderer.limit_size(4096);
    started.window.simulate_resize(8192.0, 600.0);
    started.run.run_owner_turn();
    assert_eq!(
        started.run.wake_deadline(),
        None,
        "no retry of the refused size is armed"
    );
    assert_eq!(
        started.renderer.frames_presented(),
        presented,
        "nothing is drawn at the refused size"
    );
    started.window.simulate_resize(800.0, 600.0);
    started.run.run_owner_turn();
    assert!(
        started.renderer.frames_presented() > presented,
        "a size the device takes draws again"
    );
    join_ok_after_close(started);
}

/// A rebuilt device whose limit is under the window's size keeps the
/// window's surface and draws nothing at that size, with no retry armed,
/// until the window takes a size that fits.
pub(crate) fn a_window_over_the_rebuilt_device_limit_waits_for_a_size_it_takes() {
    let observed = Observed::default();
    let started = start(&observed);
    started.window.simulate_resize(1000.0, 800.0);
    started.run.run_owner_turn();
    let presented = started.renderer.frames_presented();
    started.renderer.limit_size(700);
    started.renderer.lose_device();
    observed.schedule_rebuild();
    started.run.run_owner_turn();
    for _ in 0..8 {
        let Some(deadline) = started.run.wake_deadline() else {
            break;
        };
        wake_at(&started, deadline);
    }
    assert_eq!(
        started.renderer.recovery_attempts(),
        1,
        "the device was rebuilt"
    );
    assert_eq!(
        started.renderer.frames_presented(),
        presented,
        "nothing is drawn at the size the rebuilt device refused"
    );
    assert_eq!(
        started.run.wake_deadline(),
        None,
        "no retry of the refused size is armed"
    );
    started.window.simulate_resize(640.0, 480.0);
    started.run.run_owner_turn();
    assert!(
        started.renderer.frames_presented() > presented,
        "a size the rebuilt device takes draws again"
    );
    join_ok_after_close(started);
}

/// A size a lost device refused is tried again once the device is rebuilt,
/// since the new device may take it, without waiting for a resize: whether
/// the window saw the device lost (a rebuild failed first) or the loss and
/// the rebuild fell in one turn.
pub(crate) fn a_rebuilt_device_tries_the_refused_size_again() {
    for failing_rebuilds in [1, 0] {
        let observed = Observed::default();
        let started = start(&observed);
        started.renderer.limit_size(4096);
        started.window.simulate_resize(8192.0, 600.0);
        started.run.run_owner_turn();
        let presented = started.renderer.frames_presented();
        // The rebuilt device takes any size.
        started.renderer.limit_size(i32::MAX);
        started.renderer.lose_device();
        started.renderer.fail_recoveries(failing_rebuilds);
        observed.schedule_rebuild();
        started.run.run_owner_turn();
        for _ in 0..8 {
            if started.renderer.frames_presented() > presented {
                break;
            }
            let Some(deadline) = started.run.wake_deadline() else {
                break;
            };
            wake_at(&started, deadline);
        }
        assert_eq!(
            started.renderer.recovery_attempts(),
            failing_rebuilds + 1,
            "the device was rebuilt"
        );
        assert!(
            started.renderer.frames_presented() > presented,
            "the rebuilt device drew at the size the lost one refused \
             ({failing_rebuilds} failed rebuilds first)"
        );
        join_ok_after_close(started);
    }
}

/// A panic of the renderer while it resizes a window is reported, and the
/// window still reaches its new size: the frame that met the panic is
/// retried, and the retry applies the size. An earlier frame's panic of
/// another kind does not take that retry away.
pub(crate) fn a_panicking_resize_is_reported_and_the_window_reaches_its_size() {
    let observed = Observed::default();
    let started = start(&observed);
    // A render that panicked: its frame fails, unretried.
    started.renderer.panic_in_next_frames(1);
    observed.schedule_rebuild();
    started.run.run_owner_turn();
    let presented = started.renderer.frames_presented();
    started.renderer.panic_in_next_resizes(1);
    started.window.simulate_resize(700.0, 500.0);
    started.run.run_owner_turn();
    assert_eq!(
        observed.frame_panics.load(Ordering::SeqCst),
        2,
        "the render's and the resize's panics were reported to the frame-failure handler"
    );
    for _ in 0..8 {
        if started.renderer.frames_presented() > presented {
            break;
        }
        let Some(deadline) = started.run.wake_deadline() else {
            break;
        };
        wake_at(&started, deadline);
    }
    assert!(
        started.renderer.frames_presented() > presented,
        "the window drew at its new size after the panic"
    );
    join_ok_after_close(started);
}

/// A resize the renderer panics on every time is retried once, not on every
/// frame after it.
pub(crate) fn a_resize_that_keeps_panicking_is_not_retried_forever() {
    const PANICS: u32 = 8;
    let observed = Observed::default();
    let started = start(&observed);
    started.renderer.panic_in_next_resizes(PANICS);
    started.window.simulate_resize(700.0, 500.0);
    started.run.run_owner_turn();
    // The loop as a desktop runs it, until it has nothing to wake for: a
    // wake deadline brings the frame it was asked for (`wake_at`), as a
    // desktop loop's does. A wake of the window for its own reasons may try
    // the size again; a retry on every display period would report a panic
    // on each.
    for _ in 0..2 * PANICS {
        let Some(deadline) = started.run.wake_deadline() else {
            break;
        };
        wake_at(&started, deadline);
    }
    assert_eq!(
        started.run.wake_deadline(),
        None,
        "no retry of the panicking resize is armed"
    );
    let panics = observed.frame_panics.load(Ordering::SeqCst);
    assert!(
        (2..=3).contains(&panics),
        "the resize's panic and its one retry's were reported, and at most \
         one more from a wake the window has for its own reasons: {panics} panics"
    );
    let presented = started.renderer.frames_presented();
    started.renderer.panic_in_next_resizes(0);
    observed.schedule_rebuild();
    started.run.run_owner_turn();
    assert!(
        started.renderer.frames_presented() > presented,
        "the window's next change draws at its size"
    );
    join_ok_after_close(started);
}

/// A window at a refused size whose surface a rebuilt device dropped, and
/// whose new surface the GPU refuses, arms no retry: the frame's retry would
/// meet the refused surface the same way, every display period. Its next
/// change asks for a surface again, and a size the device takes draws.
pub(crate) fn a_window_whose_new_surface_is_refused_waits_for_its_next_change() {
    let observed = Observed::default();
    let started = start(&observed);
    let presented = started.renderer.frames_presented();
    // A window at a size past the device's limit, so its frames stop.
    started.renderer.limit_size(4096);
    started.window.simulate_resize(8192.0, 600.0);
    started.run.run_owner_turn();
    started.renderer.drop_surfaces_on_rebuild();
    started.renderer.refuse_next_restores(1);
    started.renderer.lose_device();
    observed.schedule_rebuild();
    started.run.run_owner_turn();
    assert!(
        started.renderer.recovery_attempts() >= 1,
        "the device was rebuilt"
    );
    assert_eq!(
        started.run.wake_deadline(),
        None,
        "no retry of a frame with no surface is armed"
    );
    started.window.simulate_resize(800.0, 600.0);
    started.run.run_owner_turn();
    assert!(
        started.renderer.frames_presented() > presented,
        "a size the device takes draws again"
    );
    join_ok_after_close(started);
}

/// A window whose new surface is configured at its old size, past a rebuilt
/// device's lower limit, while the platform resizes it to a size that fits,
/// draws at that size: the refusal of the old size is not its new size's.
pub(crate) fn a_new_surface_refused_at_the_old_size_draws_at_the_new_one() {
    let observed = Observed::default();
    let started = start(&observed);
    started.window.simulate_resize(1000.0, 800.0);
    started.run.run_owner_turn();
    let presented = started.renderer.frames_presented();
    started.renderer.drop_surfaces_on_rebuild();
    started.renderer.lose_device();
    started.renderer.limit_size(700);
    started.window.simulate_resize(640.0, 480.0);
    started.run.run_owner_turn();
    assert!(
        started.renderer.recovery_attempts() >= 1,
        "the device was rebuilt"
    );
    assert!(
        started.renderer.frames_presented() > presented,
        "the window drew at the size that fits"
    );
    assert_eq!(
        started.run.wake_deadline(),
        None,
        "nothing is left to retry"
    );
    // The size is the window's: its next frame draws at it too.
    let drawn = started.renderer.frames_presented();
    observed.schedule_rebuild();
    started.run.run_owner_turn();
    assert!(
        started.renderer.frames_presented() > drawn,
        "the window's next frame draws at the size that fits"
    );
    join_ok_after_close(started);
}

fn join_ok_after_close(started: Started) {
    close(&started, CloseRoute::User);
    assert!(!started.run.is_running(), "the close ended the loop");
    join_ok(started.run);
}

/// A capability whose handle is the acquiring window's lifetime, as a
/// provider that answers the window later sees it.
enum WindowLifetimeProbe {}

impl flui_platform::capability::Capability for WindowLifetimeProbe {
    type Handle = Option<flui_platform::capability::WindowLifetime>;
    const NAME: &'static str = "test.runner-close.window-lifetime";
}

struct WindowLifetimePlugin;

impl flui_platform::capability::Plugin for WindowLifetimePlugin {
    fn register(&self, registrar: &mut flui_platform::capability::CapabilityRegistrar) {
        registrar.provide::<WindowLifetimeProbe>(
            |ctx: &flui_platform::capability::ProviderContext<'_>| {
                Ok::<_, flui_platform::Unsupported>(
                    ctx.window().map(|window| window.lifetime().clone()),
                )
            },
        );
    }
}

/// What the probing root saw: the window's lifetime, and whether its state
/// was disposed when the window told its providers that it closed.
#[derive(Clone, Default)]
struct LifetimeSeen {
    lifetime: Rc<RefCell<Option<flui_platform::capability::WindowLifetime>>>,
    disposed: Rc<Cell<bool>>,
    disposed_when_told: Rc<RefCell<Option<bool>>>,
}

#[derive(Clone, StatefulView)]
struct LifetimeRoot {
    seen: LifetimeSeen,
}

struct LifetimeRootState {
    seen: LifetimeSeen,
    /// Held for its drop, which detaches the listener.
    watch: Option<flui_platform::capability::WindowCloseWatch>,
}

impl StatefulView for LifetimeRoot {
    type State = LifetimeRootState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        LifetimeRootState {
            seen: self.seen.clone(),
            watch: None,
        }
    }
}

impl ViewState<LifetimeRoot> for LifetimeRootState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        use flui_view::LifecycleContextExt as _;
        let lifetime = ctx
            .capability::<WindowLifetimeProbe>()
            .expect("the probe is registered")
            .expect("the root is in a window");
        let disposed = Rc::clone(&self.seen.disposed);
        let told = Rc::clone(&self.seen.disposed_when_told);
        self.watch = Some(lifetime.on_close(move || {
            told.replace(Some(disposed.get()));
        }));
        self.seen.lifetime.replace(Some(lifetime));
    }

    fn dispose(&mut self) {
        self.seen.disposed.set(true);
    }

    fn build(&self, _view: &LifetimeRoot, _ctx: &dyn BuildContext) -> impl IntoView {
        flui_widgets::SizedBox::new(10.0, 10.0)
    }
}

/// The runner's close of a UI runtime's last window tells the window's
/// providers that it closed as the close begins, before its tree is
/// disposed, as every other close does: a dialog modal to it ends there.
pub(crate) fn a_last_window_close_tells_its_providers_before_the_tree_goes() {
    let seen = LifetimeSeen::default();
    let application = Application::new()
        .config(AppConfig::new().exit_policy(ExitPolicy::OnLastWindowClosed))
        .plugin(WindowLifetimePlugin);
    let run = HeadlessRun::start(application, LifetimeRoot { seen: seen.clone() });
    run.run_owner_turn();
    let lifetime = seen
        .lifetime
        .borrow()
        .clone()
        .expect("the root acquired its window's lifetime");
    assert!(!lifetime.is_closed());
    let window = run
        .open_windows()
        .into_iter()
        .next()
        .expect("the main window");

    assert!(window.simulate_close(), "the window closes");
    run.run_owner_turn();
    assert!(lifetime.is_closed(), "the window reads as closed");
    assert_eq!(
        *seen.disposed_when_told.borrow(),
        Some(false),
        "the providers were told as the close began, before the tree was disposed"
    );
    let _report = run.join().expect("the run returns Ok");
}

#[test]
fn runner_close() {
    crate::run_table(
        "runner_close",
        &[
            (
                "last_window_close_returns_ok_on_both_routes",
                last_window_close_returns_ok_on_both_routes,
            ),
            (
                "last_window_close_releases_the_runtime_through_the_runner",
                last_window_close_releases_the_runtime_through_the_runner,
            ),
            (
                "a_last_window_close_tells_its_providers_before_the_tree_goes",
                a_last_window_close_tells_its_providers_before_the_tree_goes,
            ),
            (
                "closing_with_a_pending_load_retires_the_future_once",
                closing_with_a_pending_load_retires_the_future_once,
            ),
            (
                "a_late_completion_after_close_requests_no_frame",
                a_late_completion_after_close_requests_no_frame,
            ),
            (
                "a_second_close_request_tears_down_once",
                a_second_close_request_tears_down_once,
            ),
            (
                "close_requested_inside_a_frame_runs_once_on_the_next_turn",
                close_requested_inside_a_frame_runs_once_on_the_next_turn,
            ),
            (
                "the_runner_sleeps_until_the_failure_retry_deadline",
                the_runner_sleeps_until_the_failure_retry_deadline,
            ),
            (
                "device_loss_on_the_closing_frame_still_exits_ok",
                device_loss_on_the_closing_frame_still_exits_ok,
            ),
            (
                "a_vetoed_close_disposes_nothing",
                a_vetoed_close_disposes_nothing,
            ),
            (
                "a_handler_that_closes_its_own_window_closes_it_once",
                a_handler_that_closes_its_own_window_closes_it_once,
            ),
            (
                "a_close_from_a_thread_without_a_loop_is_refused",
                a_close_from_a_thread_without_a_loop_is_refused,
            ),
            (
                "an_owner_thread_memory_receiver_is_reclaimed_per_notice",
                an_owner_thread_memory_receiver_is_reclaimed_per_notice,
            ),
            (
                "a_quit_nothing_refuses_ends_the_loop",
                a_quit_nothing_refuses_ends_the_loop,
            ),
            (
                "a_refused_quit_waits_for_the_record_then_exits",
                a_refused_quit_waits_for_the_record_then_exits,
            ),
            (
                "a_quit_the_window_stays_open_for_is_cancelled",
                a_quit_the_window_stays_open_for_is_cancelled,
            ),
            (
                "a_handle_close_is_the_owners_and_holds_no_quit",
                a_handle_close_is_the_owners_and_holds_no_quit,
            ),
            (
                "a_handle_close_the_user_pressed_is_the_users",
                a_handle_close_the_user_pressed_is_the_users,
            ),
            (
                "a_lost_device_waits_out_its_rebuild_backoff",
                a_lost_device_waits_out_its_rebuild_backoff,
            ),
            (
                "the_handle_reports_the_device_the_windows_draw_on",
                the_handle_reports_the_device_the_windows_draw_on,
            ),
            (
                "two_windows_draw_on_one_device",
                two_windows_draw_on_one_device,
            ),
            (
                "a_panicking_frame_is_reported_and_the_window_draws_again",
                a_panicking_frame_is_reported_and_the_window_draws_again,
            ),
            (
                "fonts_landing_in_a_panicked_frame_leave_the_next_change_to_draw",
                fonts_landing_in_a_panicked_frame_leave_the_next_change_to_draw,
            ),
            (
                "a_window_the_gpu_refuses_does_not_open",
                a_window_the_gpu_refuses_does_not_open,
            ),
            (
                "a_window_past_the_device_limit_waits_for_a_size_it_takes",
                a_window_past_the_device_limit_waits_for_a_size_it_takes,
            ),
            (
                "a_rebuilt_device_tries_the_refused_size_again",
                a_rebuilt_device_tries_the_refused_size_again,
            ),
            (
                "a_panicking_resize_is_reported_and_the_window_reaches_its_size",
                a_panicking_resize_is_reported_and_the_window_reaches_its_size,
            ),
            (
                "a_resize_that_keeps_panicking_is_not_retried_forever",
                a_resize_that_keeps_panicking_is_not_retried_forever,
            ),
            (
                "a_window_whose_new_surface_is_refused_waits_for_its_next_change",
                a_window_whose_new_surface_is_refused_waits_for_its_next_change,
            ),
            (
                "a_new_surface_refused_at_the_old_size_draws_at_the_new_one",
                a_new_surface_refused_at_the_old_size_draws_at_the_new_one,
            ),
            (
                "a_window_over_the_rebuilt_device_limit_waits_for_a_size_it_takes",
                a_window_over_the_rebuilt_device_limit_waits_for_a_size_it_takes,
            ),
        ],
    );
}

// It waits a real rebuild backoff (11 s), so it stands alone to run beside the table.
#[test]
fn a_given_up_device_renders_again_when_the_application_asks_alone() {
    crate::run_table(
        "a_given_up_device_renders_again_when_the_application_asks",
        &[(
            "a_given_up_device_renders_again_when_the_application_asks",
            a_given_up_device_renders_again_when_the_application_asks,
        )],
    );
}

/// Starts applications in `flui-app`'s runner on the headless platform.
struct Runner;

struct RunnerApp {
    run: HeadlessRunHandle,
    handle: AppHandle,
    events: flui_native::testing::HeadlessHostEvents,
    windows: Vec<flui_native::testing::HeadlessHostWindow>,
}

impl CloseHost for Runner {
    fn start(
        &self,
        roots: Vec<BoxedView>,
        handler: Option<CloseRequestHandler>,
    ) -> Box<dyn ClosingApp> {
        let config = AppConfig::new().exit_policy(ExitPolicy::OnLastWindowClosed);
        let config = match handler {
            Some(handler) => config.close_request_handler(handler),
            None => config,
        };
        let ready = Ready::default();
        let kept = Rc::clone(&ready);
        let application = Application::new()
            .config(config)
            .on_ready(move |handle, windows| {
                kept.replace(Some((handle.clone(), windows)));
            });
        let platform = flui_native::testing::HeadlessPlatform::new();
        let events = platform.host_events();
        let mut roots = roots.into_iter();
        let main = roots.next().expect("an application has a window");
        let run = HeadlessRun::start_on(application, main, platform);
        run.run_owner_turn();
        let (handle, opens) = ready.take().expect("on_ready ran during start");
        let opens = opens.expect("the desktop runner hands on_ready the capability");
        let started = 1 + roots.len();
        for root in roots {
            let opened = opens
                .open(NewWindow::new(), root)
                .expect("the runner admits the open");
            for _ in 0..4 {
                run.run_owner_turn();
            }
            assert!(opened.state().is_open(), "{:?}", opened.state());
            opened.detach();
        }
        let windows = run.open_windows();
        assert_eq!(windows.len(), started, "every window opened");
        Box::new(RunnerApp {
            run,
            handle,
            events,
            windows,
        })
    }
}

impl ClosingApp for RunnerApp {
    fn turn(&mut self) {
        let _raised = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.run.run_owner_turn();
        }));
    }

    fn press_close(&mut self, window: usize) {
        let _closed = self.windows[window].simulate_close();
    }

    fn is_closed(&self, window: usize) -> bool {
        let id = |window| flui_platform::PlatformWindow::id(window);
        self.run
            .open_windows()
            .iter()
            .all(|open| id(open) != id(&self.windows[window]))
    }

    fn request_quit(&mut self) {
        self.handle.request_quit().expect("the quit is accepted");
    }

    fn has_ended(&self) -> bool {
        !self.run.is_running()
    }

    fn end_session(
        &mut self,
        phase: flui_platform::SessionEndPhase,
    ) -> flui_platform::SessionEndAnswer {
        self.run.end_session(phase)
    }

    fn session_end_releases(&self) -> usize {
        self.events.session_end_releases()
    }
}

#[test]
fn the_runner_keeps_the_close_rules() {
    assert_keeps_the_close_rules(&Runner);
}
