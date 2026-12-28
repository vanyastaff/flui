//! The runner's test kit (ADR-0243): a whole application run on the headless
//! platform, driven from the test thread the way an operating system drives a
//! desktop one.
//!
//! [`HeadlessRun::start`] runs an [`Application`] as
//! [`Application::run`] does, through the same runner, on a
//! [`HeadlessPlatform`] instead of the current platform. The headless
//! platform's `run` returns once the application is up, so the test holds a
//! [`HeadlessRunHandle`] while the loop lives: it turns the owner loop, closes
//! a window as the user would and ends the session as the operating
//! system would. The headless platform has no surface a GPU could present
//! into, so every window renders with a [`StandInRenderer`], which the test
//! reads and injects faults into. [`HeadlessRunHandle::join`] tears the loop
//! down as the end of [`Application::run`] does and reports how it ended.
//!
//! The run's text shapes over the bundled faces and those registered: the
//! host's fonts, which a desktop application loads on a thread of its own, are
//! left out, so no frame of the test waits on that thread and no text measures
//! by the machine it runs on. The font collection is the thread's. A later run
//! on the thread has the faces an earlier one registered, and an application
//! that runs on it after a headless run has no host fonts either. A headless
//! run started after such an application keeps the host faces it loaded, and
//! takes those its font thread is still loading.
//!
//! One run at a time per thread: the runner keeps its loop in thread-local
//! state, as it does on a desktop.

use flui_foundation::panic::catch;
use std::any::Any;
use std::cell::RefCell;
use std::rc::Rc;

use flui_native::testing::{
    HeadlessExitReevaluation, HeadlessHostEvents, HeadlessOpenWindows, HeadlessOwnerTurns,
};
use flui_platform::{SessionEndAnswer, SessionEndPhase};
use flui_runtime::ui_runtime::FreeBudget;
use flui_view::View;

use crate::app::application::{DesktopRun, StartupWindow};
use crate::app::runner::{
    RasterFactory, StandInRenderers, StartedLoop, forget_unreported_panic, loop_turn_deadline,
    loop_wake_deadline, start_loop,
};
use crate::app::{AppHandle, Application, LaunchError};

pub use crate::app::runner::{StandInRenderer, TeardownStep};

mod app_run;
pub use app_run::AppRun;
/// The platform an application under test runs on, and a window of it as its user has it.
pub use flui_native::testing::{HeadlessHostWindow, HeadlessPlatform};
mod reload;
pub use reload::{RestartReason, ScriptedOutcome, ScriptedReload};

/// The process exit code of a run that ended with a panic: the code Rust's
/// runtime gives a process whose main thread panicked.
pub const EXIT_CODE_PANIC: i32 = 101;

/// Starts application runs on the headless platform.
#[derive(Debug)]
#[non_exhaustive]
pub struct HeadlessRun;

impl HeadlessRun {
    /// Run `application` with `root` as [`Application::run`] does, on a fresh
    /// [`HeadlessPlatform`], until it is up.
    #[must_use]
    pub fn start<V>(application: Application, root: V) -> HeadlessRunHandle
    where
        V: View + Clone + 'static,
    {
        Self::start_on(application, root, HeadlessPlatform::new())
    }

    /// [`start`](Self::start) on `platform`, built with the controls the test
    /// needs.
    #[must_use]
    pub fn start_on<V>(
        application: Application,
        root: V,
        platform: HeadlessPlatform,
    ) -> HeadlessRunHandle
    where
        V: View + Clone + 'static,
    {
        Self::start_run(
            application.into_run(move |_: &AppHandle| root.clone(), StartupWindow::Open),
            platform,
            flui_scheduler::ClockSource::Platform,
            FreeBudget::EVERYTHING,
        )
    }

    /// [`start_on`](Self::start_on), with the run reading time from `clock`: every deadline,
    /// backoff and frame time of the loop and its UI runtimes. The test moves time with
    /// [`ManualClock::advance`](flui_foundation::ManualClock::advance) and gives the turn that
    /// time asks for with [`HeadlessRunHandle::run_owner_turn_at`].
    #[must_use]
    pub fn start_on_clock<V>(
        application: Application,
        root: V,
        platform: HeadlessPlatform,
        clock: flui_foundation::ManualClock,
    ) -> HeadlessRunHandle
    where
        V: View + Clone + 'static,
    {
        Self::start_run(
            application.into_run(move |_: &AppHandle| root.clone(), StartupWindow::Open),
            platform,
            flui_scheduler::ClockSource::Manual(clock),
            FreeBudget::EVERYTHING,
        )
    }

    /// [`start_on_clock`](Self::start_on_clock) on a fresh platform, with each runtime destroying
    /// `free_budget` of what left its trees at a time, as a running application destroys 2 ms of
    /// it (ADR-0541 §3). The other forms destroy everything at the end of its frame.
    #[must_use]
    pub fn start_freeing<V>(
        application: Application,
        root: V,
        clock: flui_foundation::ManualClock,
        free_budget: FreeBudget,
    ) -> HeadlessRunHandle
    where
        V: View + Clone + 'static,
    {
        Self::start_run(
            application.into_run(move |_: &AppHandle| root.clone(), StartupWindow::Open),
            HeadlessPlatform::new(),
            flui_scheduler::ClockSource::Manual(clock),
            free_budget,
        )
    }

    /// Run `application` as [`Application::run_resident`] does, with no
    /// startup window and `factory` building each main window, on a fresh
    /// [`HeadlessPlatform`], until it is up.
    #[must_use]
    pub fn start_resident<V, F>(application: Application, factory: F) -> HeadlessRunHandle
    where
        V: View + Clone + 'static,
        F: FnMut(&AppHandle) -> V + 'static,
    {
        Self::start_resident_on(application, factory, HeadlessPlatform::new())
    }

    /// [`start_resident`](Self::start_resident) on `platform`.
    #[must_use]
    pub fn start_resident_on<V, F>(
        application: Application,
        factory: F,
        platform: HeadlessPlatform,
    ) -> HeadlessRunHandle
    where
        V: View + Clone + 'static,
        F: FnMut(&AppHandle) -> V + 'static,
    {
        Self::start_run(
            application.into_run(factory, StartupWindow::None),
            platform,
            flui_scheduler::ClockSource::Platform,
            FreeBudget::EVERYTHING,
        )
    }

    /// [`start_resident`](Self::start_resident) on a fresh platform, reading time from `clock`.
    #[cfg(test)]
    pub(crate) fn start_resident_on_clock<V, F>(
        application: Application,
        factory: F,
        clock: flui_foundation::ManualClock,
    ) -> HeadlessRunHandle
    where
        V: View + Clone + 'static,
        F: FnMut(&AppHandle) -> V + 'static,
    {
        Self::start_run(
            application.into_run(factory, StartupWindow::None),
            HeadlessPlatform::new(),
            flui_scheduler::ClockSource::Manual(clock),
            FreeBudget::EVERYTHING,
        )
    }

    /// Run the application `hook`'s entry hands over, as a development
    /// launcher's `main` does (ADR-0394 §1), on a fresh [`HeadlessPlatform`],
    /// until it is up, with `hook` installed as its reload hook.
    ///
    /// # Errors
    ///
    /// [`LaunchError::NoApplication`] when the entry hands no application
    /// over, or the error its `run` refused its application with.
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    pub fn launch(
        hook: impl flui_view::dev_reload::DevReloadHook,
    ) -> Result<HeadlessRunHandle, crate::LaunchError> {
        Ok(Self::start_run(
            crate::app::hot_reload::launcher::first_run(hook)?,
            HeadlessPlatform::new(),
            flui_scheduler::ClockSource::Platform,
            FreeBudget::EVERYTHING,
        ))
    }

    fn start_run<V, F>(
        application: DesktopRun<V, F>,
        platform: HeadlessPlatform,
        clock: flui_scheduler::ClockSource,
        free_budget: FreeBudget,
    ) -> HeadlessRunHandle
    where
        V: View + Clone + 'static,
        F: FnMut(&AppHandle) -> V + 'static,
    {
        forget_unreported_panic();
        let turns = platform.owner_turns();
        let host_events = platform.host_events();
        let windows = platform.open_windows();
        let exit_reevaluation = platform.exit_reevaluation();
        let teardown = Rc::new(RefCell::new(Vec::new()));
        let renderers = StandInRenderers::default();
        let started = catch(|| {
            start_loop(
                application,
                || Ok(Box::new(platform) as Box<dyn flui_native::Platform>),
                Rc::clone(&teardown),
                RasterFactory::StandIn(renderers.clone()),
                clock,
                free_budget,
            )
        });
        let state = match started {
            Ok(Ok(started)) => Started::Running(started),
            Ok(Err(error)) => Started::Failed(error),
            Err(payload) => {
                let message = panic_message(payload.payload());
                drop(payload);
                Started::Panicked(message)
            }
        };
        HeadlessRunHandle {
            state,
            turns,
            host_events,
            windows,
            exit_reevaluation,
            teardown,
            renderers,
        }
    }
}

enum Started {
    Running(StartedLoop),
    /// The run failed before its loop started.
    Failed(LaunchError),
    /// A panic unwound out of the platform's `run`; the loop's teardown ran
    /// during the unwind.
    Panicked(String),
}

/// A headless application run that is up: what the test drives it with.
/// Dropped without [`join`](Self::join), the loop is torn down all the same.
pub struct HeadlessRunHandle {
    state: Started,
    turns: HeadlessOwnerTurns,
    host_events: HeadlessHostEvents,
    windows: HeadlessOpenWindows,
    exit_reevaluation: HeadlessExitReevaluation,
    teardown: Rc<RefCell<Vec<TeardownStep>>>,
    renderers: StandInRenderers,
}

impl std::fmt::Debug for HeadlessRunHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HeadlessRunHandle")
            .field("running", &self.is_running())
            .finish_non_exhaustive()
    }
}

impl HeadlessRunHandle {
    /// Run one turn of the owner loop: the work posted to it since the last
    /// turn, a quit included, then the exit question the turn asked the
    /// platform to ask again, as a desktop loop does before it waits.
    pub fn run_owner_turn(&self) {
        self.turns.drive();
        self.exit_reevaluation.drive();
    }

    /// Whether the platform still runs: `false` once the application quit.
    #[must_use]
    pub fn is_running(&self) -> bool {
        self.turns.is_running()
    }

    /// The instant the application asks its loop to wake at, as a desktop
    /// loop asks before it waits for the next event: `None` when nothing is
    /// due and the loop would sleep until an event comes.
    #[must_use]
    pub fn wake_deadline(&self) -> Option<std::time::Instant> {
        loop_wake_deadline()
    }

    /// The instant the application asks its loop to give the owner a turn
    /// at, with or without a window open and with no frame: `None` when it
    /// asks for none. A desktop loop gives that turn at the instant; a test
    /// gives it with [`run_owner_turn_at`](Self::run_owner_turn_at).
    #[must_use]
    pub fn turn_deadline(&self) -> Option<std::time::Instant> {
        loop_turn_deadline()
    }

    /// Run the owner turn a desktop loop's idle wait gives when it wakes at
    /// `now`: the application's turn deadline, if due by `now`, gives the
    /// owner its turn, as the native loops give it; then the exit question,
    /// as [`run_owner_turn`](Self::run_owner_turn) asks it. A test passes the
    /// time of the manual clock it gave the run.
    pub fn run_owner_turn_at(&self, now: std::time::Instant) {
        self.turns.drive_at(now);
        self.exit_reevaluation.drive();
    }

    /// Refresh the screen of a run on a platform with
    /// [paced frames](HeadlessPlatform::with_paced_frames), at `vsync`: each
    /// window that asked for a frame since the last refresh is given one. On a
    /// manual clock `vsync` is the time the clock has
    /// [counted](flui_foundation::ManualClock::elapsed), which event times are
    /// read on there.
    pub fn refresh(&self, vsync: flui_platform::EventTime) {
        self.windows.refresh(vsync);
    }

    /// Every window the application holds open, in the order it opened: a
    /// test closes one as the user does with
    /// [`HeadlessHostWindow::simulate_close`].
    #[must_use]
    pub fn open_windows(&self) -> Vec<HeadlessHostWindow> {
        self.windows.all()
    }

    /// The font collection the loop's UI runtimes shape over now: a test
    /// reads which families it holds (`flui_painting::testing`). Called on
    /// the thread the run was started on, which holds the loop.
    #[must_use]
    pub fn font_collection(&self) -> flui_painting::FontCollection {
        crate::app::runner::runtime_font_collection()
    }

    /// The renderer `window` presents with, while the run lasts and after:
    /// `None` for a window that opened without one.
    #[must_use]
    pub fn renderer(&self, window: &HeadlessHostWindow) -> Option<StandInRenderer> {
        self.renderers.of(flui_platform::PlatformWindow::id(window))
    }

    /// Report what the operating system opened the application with, as a
    /// link the user followed or a document opened with it does: the
    /// application's handler hears it in order with the other reports, and
    /// the runner routes it ([`Application::declares`],
    /// [`Application::on_open_files`]).
    pub fn open(&self, opened: flui_platform::Opened) {
        self.host_events.open(opened);
    }

    /// Report one phase of the user's session ending, as the operating system
    /// does, and return the application's answer.
    pub fn end_session(&self, phase: SessionEndPhase) -> SessionEndAnswer {
        self.host_events.session_end(phase)
    }

    /// Report a system notice, as the operating system does: the session
    /// locking, the machine going to sleep, memory pressure. The application
    /// hears it, and the runner acts on it first (a lock clears an expiring
    /// clipboard entry, ADR-0363).
    pub fn notice(&self, notice: flui_platform::SystemNotice) {
        self.host_events.notice(notice);
    }

    /// Tear the loop down as the end of [`Application::run`] does, and report
    /// how the run ended: `Err` with what `Application::run` would return,
    /// or the exit and the teardown steps that ran.
    ///
    /// # Errors
    ///
    /// What [`Application::run`] returns for the same run.
    pub fn join(self) -> Result<ExitReport, LaunchError> {
        let exit = match self.state {
            Started::Running(started) => match catch(|| started.finish()) {
                Ok(Ok(())) => RunExit::Returned,
                Ok(Err(error)) => return Err(error),
                Err(payload) => {
                    let message = panic_message(payload.payload());
                    drop(payload);
                    RunExit::Panicked { message }
                }
            },
            Started::Failed(error) => return Err(error),
            Started::Panicked(message) => RunExit::Panicked { message },
        };
        Ok(ExitReport {
            exit,
            teardown: self.teardown.take(),
        })
    }
}

/// How a joined run ended.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ExitReport {
    /// Whether the run returned or a panic ended it.
    pub exit: RunExit,
    /// The teardown steps that ended, in the order they ran.
    pub teardown: Vec<TeardownStep>,
}

impl ExitReport {
    /// The code the process would exit with: `0` when the run returned,
    /// [`EXIT_CODE_PANIC`] when a panic ended it.
    #[must_use]
    pub fn code(&self) -> i32 {
        match self.exit {
            RunExit::Returned => 0,
            RunExit::Panicked { .. } => EXIT_CODE_PANIC,
        }
    }
}

/// How a run's loop ended.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RunExit {
    /// The run returned.
    Returned,
    /// A panic unwound out of the run, after its teardown.
    Panicked {
        /// The panic's message.
        message: String,
    },
}

fn panic_message(payload: &(dyn Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|message| (*message).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "<non-string panic payload>".to_owned())
}
