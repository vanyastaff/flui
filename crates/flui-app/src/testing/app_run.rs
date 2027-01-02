//! [`AppRun`]: the connection to a whole application on the headless platform, on a virtual
//! clock (ADR-0400 §1).

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use flui_foundation::ManualClock;
use flui_native::testing::{HeadlessHostWindow, HeadlessPlatform};
use flui_platform::{EventTime, PlatformWindow as _};
use flui_protocol::client::{
    ActionReport, CallError, ClockAdvance, ClockReading, Connection, EndChecks, FRAME, VirtualClock,
};
use flui_protocol::error::{ErrorCode, ErrorObject};
use flui_protocol::input::{ActionSequence, InputParams};
use flui_protocol::method::{
    InputInject, InputReleaseActions, TargetsWindow as _, WaitUntil, WindowMethod,
};
use flui_protocol::report::{Check, Outcome, UnpassedCheck};
use flui_protocol::session::{ClientRole, WindowParams};
use flui_protocol::tree::WindowId;
use flui_protocol::wait::{Condition, WaitOutcome, WaitParams};
use flui_runtime::frame_failure::{
    FrameFailureHandler, FrameFailureHandlerFactory, FrameFailureKind, FrameFailureReport,
};
use flui_view::View;
use flui_view::dev_agent::{AgentWindow, DevAgentHook, WindowLease};

use super::{HeadlessRun, HeadlessRunHandle, RunExit, StandInRenderer};
use crate::app::Application;
use crate::app::runner::{held_panic_text, loop_presentation};

/// How much of the run's clock a call that the window serves at once may still take to be
/// answered, past what its parameters say the window may hold it for.
const ANSWER_LIMIT: Duration = Duration::from_secs(1);

/// How much of the run's clock an application has to show a window.
const WINDOW_LIMIT: Duration = Duration::from_secs(5);

/// A connection to one window of an application that runs whole, on the headless platform and a
/// virtual clock (ADR-0400 §1): its start, its plugins, its windows, what the operating system
/// opens it with and its end are the ones [`Application::run`] gives it.
///
/// It is a [`Connection`] and a [`VirtualClock`], so a `Tester` attached to it has the verbs a
/// tester of one view has, and a wait of five seconds costs the test the frames it runs:
///
/// ```
/// use flui_app::{Application, testing::AppRun};
/// use flui_testing::scenario::{Tester, find, matcher::exists};
/// use flui_widgets::Text;
///
/// let run = AppRun::start(Application::new(), Text::new("Hello"));
/// let mut t = Tester::attach_any(run);
/// t.expect(&find::text("Hello"), exists());
/// t.finish();
/// ```
///
/// [`next_window`](Self::next_window) connects to a window the application opens later, and a
/// tester of each may go on beside the other: they share the application and its clock.
/// [`app`](Self::app) is the application's operating system, which opens it with a link or ends
/// its session, and [`native_window`](Self::native_window) the window's, which the user closes
/// or resizes.
///
/// The end of a test lets go of the window. The application ends with the last connection to
/// it, as the end of [`Application::run`] ends one, and a panic that ended it fails that end
/// (the check `run`).
///
/// The renderer is a stand-in, so there is no frame to read or to compare with a golden. The
/// runner composes both halves of settledness (`HostHalf::Complete`), so `wait.settled` reports
/// `SettleScope::Complete` and waits on both runtime work and host-side background work.
///
/// One run at a time per thread, as [`HeadlessRun`] has it.
pub struct AppRun {
    window: WindowId,
    /// `None` once the end of the test let go of the window.
    open: Option<Open>,
    /// Where the clock stood at the end of the test.
    ended: ClockReading,
}

/// What a connection holds until the end of its test.
struct Open {
    /// The test is at its end: what fails now is the end's to report, not a step's.
    ending: bool,
    lease: WindowLease,
    /// A clone keeps the window's semantics collected while it lives.
    _window: AgentWindow,
    app: Rc<App>,
}

/// The application the connections to its windows share.
struct App {
    run: HeadlessRunHandle,
    clock: ManualClock,
    opened: Receiver<AgentWindow>,
    /// What the application's code failed with and its runtimes contained.
    failures: Receiver<Failure>,
    /// The windows that opened and no connection has taken, in the order they opened.
    waiting: RefCell<VecDeque<AgentWindow>>,
}

/// One failure of the application's code, and the window whose runtime contained it.
struct Failure {
    window: Option<WindowId>,
    what: String,
}

impl Failure {
    fn of(report: &FrameFailureReport) -> Option<Self> {
        Some(Self {
            window: WindowId::from_u64(report.address.presentation_id.as_u64()),
            what: failure_of(&report.kind)?,
        })
    }

    /// What failed, with its window where that is not `asking`, the window of the test that is
    /// told of it.
    fn told_to(self, asking: Option<WindowId>) -> String {
        match (self.window, asking) {
            (Some(window), Some(asking)) if window != asking => {
                format!("in window {window}: {}", self.what)
            }
            _ => self.what,
        }
    }
}

/// Hands the windows of the application to its connections. The hook is `Send`, and they read it
/// on the thread of the run.
struct Opened(Sender<AgentWindow>);

impl DevAgentHook for Opened {
    fn attach(&mut self) -> bool {
        true
    }

    fn window_opened(&mut self, window: AgentWindow) {
        // The application outlives its connections by its teardown, which nobody listens to.
        let _ = self.0.send(window);
    }
}

impl std::fmt::Debug for AppRun {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppRun")
            .field("window", &self.window)
            .field("ended", &self.open.is_none())
            .finish_non_exhaustive()
    }
}

impl AppRun {
    /// Run `application` with `root` as [`Application::run`] does, and connect to its first
    /// window.
    ///
    /// # Panics
    ///
    /// As [`try_start`](Self::try_start) fails.
    #[must_use]
    pub fn start<V>(application: Application, root: V) -> Self
    where
        V: View + Clone + 'static,
    {
        Self::try_start(application, root, HeadlessPlatform::new())
            .unwrap_or_else(|error| panic!("the application showed no window to test: {error}"))
    }

    /// [`start`](Self::start) on `platform`, built with the controls the test needs, for an
    /// application that may not start.
    ///
    /// # Errors
    ///
    /// [`CallError::Failed`] when no window showed content within five seconds of the run's
    /// clock, with how the run ended where it did.
    pub fn try_start<V>(
        mut application: Application,
        root: V,
        platform: HeadlessPlatform,
    ) -> Result<Self, CallError>
    where
        V: View + Clone + 'static,
    {
        let clock = ManualClock::new();
        let (hook, opened) = channel();
        let (contained, failures) = channel();
        let heard = move |report: &FrameFailureReport| {
            if let Some(failure) = Failure::of(report) {
                // Nobody listens any more once the run was joined and its failures read.
                let _ = contained.send(failure);
            }
        };
        application.config = application.config.dev_agent(Opened(hook));
        application.config.frame_failure_handler = Some(
            application
                .config
                .frame_failure_handler
                .take()
                .unwrap_or_else(|| {
                    FrameFailureHandlerFactory::new(|| FrameFailureHandler::new(|_| {}))
                })
                .heard_by(heard),
        );
        Self::connect(App {
            run: HeadlessRun::start_on_clock(
                application,
                root,
                platform.with_paced_frames(),
                clock.clone(),
            ),
            clock,
            opened,
            failures,
            waiting: RefCell::default(),
        })
    }

    /// A connection to the first window of `app`.
    fn connect(app: App) -> Result<Self, CallError> {
        let app = Rc::new(app);
        Self::to_next_window(&app).map_err(|error| {
            let mut why = app.failed(None);
            why.extend(App::end(app, None));
            because(error, &why)
        })
    }

    /// A connection to the next window the application opens that no connection drives yet, in
    /// the order they opened: at once where one waits, and otherwise the application runs until
    /// one shows content.
    ///
    /// # Errors
    ///
    /// [`CallError::Failed`] when none did within five seconds of the run's clock, or the
    /// application ended, with what the application's code failed with meanwhile.
    pub fn next_window(&mut self) -> Result<Self, CallError> {
        let app = &self.open()?.app;
        Self::to_next_window(app).map_err(|error| {
            let mut why = app.failed(Some(self.window));
            why.extend(held_panic());
            because(error, &why)
        })
    }

    /// What the connection holds, unless its test ended.
    fn open(&self) -> Result<&Open, CallError> {
        self.open
            .as_ref()
            .ok_or_else(|| gone("the test has ended: its window was let go"))
    }

    fn to_next_window(app: &Rc<App>) -> Result<Self, CallError> {
        let window = app.next_opened()?;
        let mut asked = window
            .lease(ClientRole::Driver)
            .map_err(CallError::Failed)?;
        let lease = app
            .run_until(ANSWER_LIMIT, || asked.try_take())
            .ok_or_else(|| gone("the window did not admit its test"))?
            .map_err(CallError::Failed)?;
        let connection = Self {
            window: window.id(),
            open: Some(Open {
                ending: false,
                lease,
                _window: window,
                app: Rc::clone(app),
            }),
            ended: ClockReading::new(Duration::ZERO, true),
        };
        // The window collects its semantics from the frame after its agent took it.
        if let Some(native) = connection.native_window() {
            native.request_redraw();
        }
        app.tick(FRAME);
        Ok(connection)
    }

    /// The application's run as its operating system has it: what opens it, ends the session
    /// and tells it notices, the windows it holds open, its loop. `None` once the test ended.
    #[must_use]
    pub fn app(&self) -> Option<&HeadlessRunHandle> {
        self.open.as_ref().map(|open| &open.app.run)
    }

    /// The window as the system that shows it has it, which closes, resizes or covers it as the
    /// user does; `None` once it closed or the test ended.
    #[must_use]
    pub fn native_window(&self) -> Option<HeadlessHostWindow> {
        self.app()?
            .open_windows()
            .into_iter()
            .find(|native| loop_presentation(native.id()) == Some(self.window))
    }

    /// The frames the window presented; `None` once it closed or the test ended.
    fn frames(&self) -> Option<u64> {
        let native = self.native_window()?;
        self.app()?
            .renderer(&native)
            .as_ref()
            .map(StandInRenderer::frames_presented)
    }
}

impl Open {
    /// Whether the window still answers its test.
    fn answers(&self) -> bool {
        !self.lease.is_ended() && self.app.run.is_running()
    }

    /// An error with what the application's code failed with since this was last asked, or with
    /// the panic that ended the application; nothing where neither is, or at the test's end,
    /// which reports them itself.
    fn check(&self) -> Result<(), CallError> {
        if self.ending {
            return Ok(());
        }
        let mut failed = self.app.failed(Some(self.lease.window()));
        failed.extend(held_panic());
        if failed.is_empty() {
            return Ok(());
        }
        Err(CallError::Failed(ErrorObject::new(
            ErrorCode::Platform,
            format!("the application failed: {}", failed.join("; ")),
        )))
    }

    /// The call had no answer: the input the lease holds is asked to be released, and whether
    /// the agent answered that it did is read, never assumed.
    fn unanswered(&self, may_have_run: bool) -> CallError {
        let released = self
            .lease
            .call::<InputReleaseActions>(WindowParams::new(self.lease.window()))
            .ok()
            .and_then(|mut release| self.app.run_until(ANSWER_LIMIT, || release.try_take()))
            .is_some_and(|released| released.is_ok());
        CallError::Unanswered {
            may_have_run,
            released,
        }
    }
}

impl App {
    /// The next window that opened and nobody took.
    fn next_opened(&self) -> Result<AgentWindow, CallError> {
        self.run_until(WINDOW_LIMIT, || {
            let mut waiting = self.waiting.borrow_mut();
            waiting.extend(self.opened.try_iter());
            waiting.retain(AgentWindow::is_open);
            waiting.pop_front()
        })
        .ok_or_else(|| {
            CallError::Failed(ErrorObject::new(
                ErrorCode::NotFound,
                if self.run.is_running() {
                    format!("the application opened no window within {WINDOW_LIMIT:?}")
                } else {
                    "the application ended before it opened a window".to_owned()
                },
            ))
        })
    }

    /// Run the application's loop until `answered` answers, at most `limit` of its clock, a
    /// frame at a time: `None` when it did not, or once the application ended.
    fn run_until<T>(&self, limit: Duration, mut answered: impl FnMut() -> Option<T>) -> Option<T> {
        let end = self.clock.elapsed().saturating_add(limit);
        // What was asked is served at the instant it was asked.
        self.run.run_owner_turn();
        loop {
            if let Some(answer) = answered() {
                return Some(answer);
            }
            let left = end.saturating_sub(self.clock.elapsed());
            if left.is_zero() || !self.run.is_running() {
                return None;
            }
            self.tick(left.min(FRAME));
        }
    }

    /// Move the clock by `by`, a frame at most, and refresh the screen: the loop has its turn at
    /// each deadline on the way, as a desktop loop wakes from its sleep, and each window the
    /// frame it asked for.
    fn tick(&self, by: Duration) {
        let end = self.now() + by;
        while let Some(due) = self.run.turn_deadline().filter(|due| *due <= end) {
            let now = self.now();
            self.clock.advance(due.saturating_duration_since(now));
            self.run.run_owner_turn_at(self.now());
            if !self.run.is_running() {
                return;
            }
            // One turn serves every deadline not later than it, so one that still is has been
            // served at this instant.
            if self
                .run
                .turn_deadline()
                .is_some_and(|again| again <= self.now())
            {
                break;
            }
        }
        self.clock
            .advance(end.saturating_duration_since(self.now()));
        if self.run.wake_deadline().is_some_and(|due| due <= end) {
            for window in self.run.open_windows() {
                window.request_redraw();
            }
        }
        self.run.refresh(EventTime::from_nanos(
            u64::try_from(self.clock.elapsed().as_nanos()).unwrap_or(u64::MAX),
        ));
        // What the frames posted to the loop is done before anything reads what they left.
        self.run.run_owner_turn();
    }

    fn now(&self) -> std::time::Instant {
        flui_foundation::MonotonicClock::now(&self.clock)
    }

    /// What the application's code failed with since this was last asked, in any of its windows,
    /// as the test of the window `asking` is told it.
    fn failed(&self, asking: Option<WindowId>) -> Vec<String> {
        self.failures
            .try_iter()
            .map(|failure| failure.told_to(asking))
            .collect()
    }

    /// Tear the application down, once nothing else holds it: what its code failed with on the
    /// way, and how the run ended where it did not return. While another connection holds it, the
    /// panic that ends it is told already: the test may never end the other.
    fn end(self: Rc<Self>, asking: Option<WindowId>) -> Vec<String> {
        let Some(app) = Rc::into_inner(self) else {
            return held_panic().into_iter().collect();
        };
        let ended = match app.run.join() {
            Err(error) => Some(format!("the run failed: {error}")),
            Ok(report) => match report.exit {
                RunExit::Returned => None,
                RunExit::Panicked { message } => Some(format!("the run panicked: {message}")),
            },
        };
        let failed = app.failures.try_iter();
        failed
            .map(|failure| failure.told_to(asking))
            .chain(ended)
            .collect()
    }
}

/// Each connection to a window of the run is one more of these; the application ends with the
/// last.
impl Connection for AppRun {
    fn window(&mut self) -> Result<WindowId, CallError> {
        Ok(self.window)
    }

    fn call<M: WindowMethod>(&mut self, mut params: M::Params) -> Result<M::Output, CallError> {
        params.address(self.window);
        let limit = params.holds_for().saturating_add(ANSWER_LIMIT);
        // A call that does not repeat may have run when its answer does not come (ADR-0421 §4).
        let repeats = M::repeats(&params);
        let open = self.open()?;
        let outcome = match open.lease.call::<M>(params) {
            Err(refused) => Err(CallError::Failed(refused)),
            Ok(mut answer) => match open.app.run_until(limit, || answer.try_take()) {
                Some(answered) => answered.map_err(CallError::Failed),
                None if !open.app.run.is_running() => Err(gone("the application ended")),
                None => Err(open.unanswered(!repeats)),
            },
        };
        // What failed says more than what the call was answered, but an unanswered one is told as
        // it is: input may still be held, and the test may not go on past that.
        if !matches!(outcome, Err(CallError::Unanswered { .. })) {
            open.check()?;
        }
        outcome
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
        let Some(open) = &self.open else {
            return self.ended;
        };
        let mut reading = ClockReading::new(open.app.clock.elapsed(), true);
        reading.frame = self.frames();
        reading
    }

    /// The settle and the audit. The application is torn down whole and unread, so what it published
    /// is not held to its render tree, and neither the tester's drop ledger nor what a window left
    /// behind is checked.
    fn end_checks(&self) -> EndChecks {
        EndChecks::default()
            .semantics(false)
            .drop_ledger(false)
            .left_behind(false)
    }

    fn finish(&mut self, checks: &EndChecks) -> Vec<UnpassedCheck> {
        let Some(open) = &mut self.open else {
            return Vec::new();
        };
        open.ending = true;
        let answers = |run: &Self| run.open.as_ref().is_some_and(Open::answers);
        let mut unpassed = Vec::new();
        // A window the application closed, or one of an application that ended, has nothing to
        // settle and no tree to audit, and it may close while either runs: what a check answered
        // then is that the window went.
        let runs: [fn(&EndChecks, &mut Self) -> Vec<UnpassedCheck>; 2] = [
            |checks, run| checks.settled(run).into_iter().collect(),
            |checks, run| checks.audited(run),
        ];
        for check in runs {
            if answers(self) {
                let unmet = check(checks, self);
                if answers(self) {
                    unpassed.extend(unmet);
                }
            }
        }
        let unread = [
            (checks.semantics, "semantics"),
            (checks.drop_ledger, "drop_ledger"),
            (checks.left_behind, "left_behind"),
        ];
        unpassed.extend(
            unread
                .into_iter()
                .filter(|(asked, _)| *asked)
                .map(|(_, name)| {
                    UnpassedCheck::cannot_verify(
                        name,
                        "the application is torn down whole, and what it held is not read",
                        None,
                    )
                }),
        );
        self.ended = self.now();
        let mut failed = Vec::new();
        if let Some(Open {
            ending: _,
            lease,
            _window: window,
            app,
        }) = self.open.take()
        {
            // The owner lets go of what the lease holds at its next turn.
            drop((lease, window));
            app.run.run_owner_turn();
            failed.extend(app.failed(Some(self.window)));
            failed.extend(App::end(app, Some(self.window)));
        }
        if !failed.is_empty() {
            unpassed.extend(UnpassedCheck::try_from_check(Check::new(
                "run",
                Outcome::Failed {
                    reason: failed.join("; "),
                },
            )));
        }
        unpassed
    }
}

impl VirtualClock for AppRun {
    fn advance(&mut self, by: Duration) -> Result<ClockAdvance, CallError> {
        let before = self.frames();
        let open = self.open()?;
        let ran = open.app.run_until(by, || None::<()>);
        debug_assert!(ran.is_none(), "nothing answers an advance but its end");
        open.check()?;
        if !open.app.run.is_running() {
            return Err(gone("the application ended"));
        }
        // A window that closed on the way presented what nobody counts any more.
        let frames = self.frames().zip(before);
        Ok(ClockAdvance::new(
            frames.map_or(0, |(after, before)| after.saturating_sub(before)),
        ))
    }
}

/// What a connection answers of a window or an application that is no more.
fn gone(why: &str) -> CallError {
    CallError::Failed(ErrorObject::new(ErrorCode::Gone, why))
}

/// The panic that ends the thread's run, held until the run is joined.
fn held_panic() -> Option<String> {
    held_panic_text().map(|what| format!("the run panicked: {what}"))
}

/// `error` with `why` beside it, where anything says why.
fn because(error: CallError, why: &[String]) -> CallError {
    match error {
        CallError::Failed(refused) if !why.is_empty() => CallError::Failed(ErrorObject::new(
            refused.code,
            format!("{}: {}", refused.message, why.join("; ")),
        )),
        CallError::Failed(_) | CallError::Unanswered { .. } | _ => error,
    }
}

/// What `kind` says the application's code failed with. A lost device and work the GPU refused
/// are not its failures: a test makes them on the stand-in renderer to see what it does then.
fn failure_of(kind: &FrameFailureKind) -> Option<String> {
    Some(match kind {
        FrameFailureKind::DeviceLost { .. } | FrameFailureKind::GpuFault { .. } => return None,
        FrameFailureKind::CallbackPanic { message, .. } => {
            format!("a callback panicked: {message}")
        }
        FrameFailureKind::RecoveredPanic { hook, message, .. } => {
            format!("{hook:?} panicked: {message}")
        }
        FrameFailureKind::PaintPanic {
            render_object,
            message,
            ..
        } => format!("the paint of {render_object} panicked: {message}"),
        FrameFailureKind::DestructorPanic {
            destroyed, message, ..
        } => format!("the destructor of a removed {destroyed} panicked: {message}"),
        FrameFailureKind::SegmentPanic { message, .. }
        | FrameFailureKind::SamplingPanic { message, .. } => format!("a frame panicked: {message}"),
        FrameFailureKind::Pipeline { error } => format!("a frame was refused: {error}"),
        other => format!("{other:?}"),
    })
}
