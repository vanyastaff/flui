//! The runner's teardown: how an application exits after a last window
//! closes, a callback panics or the session ends. Each row runs a whole
//! application on the headless platform through `flui_app::testing`.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use flui_app::testing::{HeadlessRun, HeadlessRunHandle, RunExit, TeardownStep};
use flui_app::{AppConfig, AppHandle, Application, ExitPolicy, ServiceDefinition, ServiceLifetime};
use flui_platform::{SessionEndAnswer, SessionEndPhase};
use flui_view::NewWindow;

/// The order every loop's teardown runs in.
const TEARDOWN_ORDER: [TeardownStep; 6] = [
    TeardownStep::MainWindow,
    TeardownStep::UiRuntimes,
    TeardownStep::Flush,
    TeardownStep::Services,
    TeardownStep::Execution,
    TeardownStep::NativeResources,
];

/// An application whose one window, opened when it is ready, holds a UI
/// runtime and needs no GPU, and which exits when its last window closes.
/// It hands its control to `ready`.
fn one_window_app(ready: Rc<RefCell<Option<AppHandle>>>) -> Application {
    one_window_app_with(AppConfig::new(), ready)
}

/// The factory of an application that opens no main window.
fn no_main_window(_: &AppHandle) -> flui_widgets::Text {
    panic!("no main window is opened")
}

/// [`one_window_app`] with `config`'s services.
fn one_window_app_with(config: AppConfig, ready: Rc<RefCell<Option<AppHandle>>>) -> Application {
    Application::new()
        .config(config.exit_policy(ExitPolicy::OnLastWindowClosed))
        .on_ready(move |handle, windows| {
            windows
                .expect("the desktop runner hands on_ready the capability")
                .open(NewWindow::new(), flui_widgets::SizedBox::square(10.0))
                .expect("the runner admits the open")
                .detach();
            ready.replace(Some(handle.clone()));
        })
}

/// `application`, a [`one_window_app`], run resident until the window it
/// opened is open, at most a few owner turns.
fn start_one_window(application: Application) -> HeadlessRunHandle {
    let run = HeadlessRun::start_resident(application, no_main_window);
    for _ in 0..8 {
        if !run.open_windows().is_empty() {
            break;
        }
        run.run_owner_turn();
    }
    run
}

/// Closing the last window, as the user does, ends the loop: the run returns
/// `Ok`, exits with code 0 and tears down every step in order.
pub(crate) fn closing_the_last_window_returns_ok() {
    let handle = Rc::new(RefCell::new(None));
    let run = start_one_window(one_window_app(Rc::clone(&handle)));
    let windows = run.open_windows();
    assert_eq!(windows.len(), 1, "the ready callback opened one window");
    assert!(windows[0].simulate_close(), "the application lets it close");
    run.run_owner_turn();
    assert!(
        !run.is_running(),
        "the last window's close quit the platform"
    );

    let report = run.join().expect("an ordinary close returns Ok");
    assert_eq!(report.exit, RunExit::Returned);
    assert_eq!(report.code(), 0);
    assert_eq!(report.teardown, TEARDOWN_ORDER);
}

/// A quit the program asks for, which no window refuses, ends the loop as a
/// closed last window does.
pub(crate) fn a_program_quit_returns_ok() {
    let handle = Rc::new(RefCell::new(None));
    let run = start_one_window(one_window_app(Rc::clone(&handle)));
    let handle = handle.take().expect("on_ready ran during start");
    handle.request_quit().expect("the loop accepts a quit");
    // The application's turn asks the windows, which refuse nothing; the
    // platform quits on the turn after.
    run.run_owner_turn();
    run.run_owner_turn();
    assert!(!run.is_running(), "the quit reached the platform");

    let report = run.join().expect("a program quit returns Ok");
    assert_eq!(report.code(), 0);
    assert_eq!(report.teardown, TEARDOWN_ORDER);
}

/// A run joined while its loop still runs is torn down all the same.
pub(crate) fn joining_a_running_loop_tears_it_down() {
    let handle = Rc::new(RefCell::new(None));
    let run = start_one_window(one_window_app(Rc::clone(&handle)));
    assert!(run.is_running());

    let report = run.join().expect("teardown of a running loop returns Ok");
    assert_eq!(report.code(), 0);
    assert_eq!(report.teardown, TEARDOWN_ORDER);
}

/// A session end the application has no reason to hold up proceeds, and
/// the loop is asked to quit (ADR-0260 §6) and torn down as after any other
/// end.
pub(crate) fn a_session_end_with_nothing_to_save_proceeds() {
    let handle = Rc::new(RefCell::new(None));
    let run = start_one_window(one_window_app(Rc::clone(&handle)));
    assert_eq!(
        run.end_session(SessionEndPhase::Query),
        SessionEndAnswer::Proceed
    );
    run.end_session(SessionEndPhase::Ending);
    run.run_owner_turn();
    assert!(!run.is_running(), "the session's end quit the loop");

    let report = run.join().expect("teardown after a session end returns Ok");
    assert_eq!(report.teardown, TEARDOWN_ORDER);
}

/// How long a job blocks that never looks at its cancellation.
const HUNG: Duration = Duration::from_secs(30);

/// A service that ignores its cancellation and a compute job that never
/// returns cost the exit no more than its budget: the services and the
/// pools share one deadline, six seconds from the flush (ADR-0258 §7),
/// instead of five seconds each.
pub(crate) fn a_hung_service_and_compute_job_end_within_the_exit_budget() {
    let hung = ServiceDefinition::new("hung", ServiceLifetime::StopsWithLastWindow, |context| {
        let job = context
            .spawner()
            .spawn_compute("hung compute", |_| std::thread::sleep(HUNG))
            .expect("the compute lane takes the job");
        Box::pin(async move {
            // Blocks its IO worker without an await point, so neither the
            // service's cancellation nor the pool's reaches it.
            std::thread::sleep(HUNG);
            drop(job);
        })
    });
    let handle = Rc::new(RefCell::new(None));
    let run = start_one_window(one_window_app_with(
        AppConfig::new().service(hung),
        Rc::clone(&handle),
    ));
    // The service and its job reach their workers before the exit starts.
    std::thread::sleep(Duration::from_millis(100));

    let started = Instant::now();
    let report = run.join().expect("an exit past hung work returns Ok");
    let took = started.elapsed();
    assert_eq!(report.teardown, TEARDOWN_ORDER);
    // Six seconds of budget and one of slack; the old per-step graces took
    // ten or more.
    assert!(
        took < Duration::from_secs(7),
        "the exit took {took:?}, past the six-second budget"
    );
}

/// An application whose watcher service hands out its lifecycle watch and
/// runs until the watch ends, ignoring its cancellation; the flag says it
/// returned.
fn watched_application() -> (
    Application,
    std::sync::mpsc::Receiver<flui_app::LifecycleWatch>,
    std::sync::Arc<std::sync::atomic::AtomicBool>,
) {
    let (watches, watched) = std::sync::mpsc::channel();
    let ended = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let ended_in = std::sync::Arc::clone(&ended);
    let watcher = ServiceDefinition::new(
        "watcher",
        ServiceLifetime::StopsWithLastWindow,
        move |context| {
            watches
                .send(context.lifecycle().clone())
                .expect("the test waits for the watch");
            let mut watch = context.lifecycle().clone();
            let ended = std::sync::Arc::clone(&ended_in);
            Box::pin(async move {
                while watch.changed().await.is_some() {}
                ended.store(true, std::sync::atomic::Ordering::SeqCst);
            })
        },
    );
    let application = Application::new().config(
        AppConfig::new()
            .exit_policy(ExitPolicy::OnLastWindowClosed)
            .service(watcher),
    );
    (application, watched, ended)
}

/// A service watches the application's lifecycle from its own thread: the
/// window's suspension pauses the application, its return resumes it, the
/// last window's retirement detaches it, and the loop's end ends the watch,
/// so a service waiting on it returns; a second run on the same thread
/// watches a lifecycle of its own.
///
/// Fails against a runner that never feeds the services' lifecycle (the
/// watch stays `Detached`), and against one that never closes it at the
/// loop's end (the service waits past its join and never returns).
pub(crate) fn a_service_watches_the_application_pause_and_resume() {
    use flui_platform::WindowExecutionState::{Running, Suspended};
    use flui_scheduler::AppLifecycleState::{Detached, Paused, Resumed};

    let (application, watched, ended) = watched_application();
    let run = HeadlessRun::start(application, flui_widgets::SizedBox::new(10.0, 10.0));
    run.run_owner_turn();
    let watch = watched
        .recv_timeout(Duration::from_secs(5))
        .expect("the service started with the loop");
    let window = run.open_windows().pop().expect("the main window is open");
    window.simulate_focus(true);
    run.run_owner_turn();
    assert_eq!(watch.current(), Resumed, "the focused window runs");

    window.simulate_focus(false);
    window.simulate_execution_state(Suspended);
    run.run_owner_turn();
    assert_eq!(watch.current(), Paused, "the suspended window pauses it");

    window.simulate_execution_state(Running);
    window.simulate_focus(true);
    run.run_owner_turn();
    assert_eq!(watch.current(), Resumed, "its return resumes it");

    assert!(window.simulate_close(), "the application lets it close");
    run.run_owner_turn();
    assert_eq!(
        watch.current(),
        Detached,
        "the last runtime retired with its window"
    );
    run.join().expect("an ordinary close returns Ok");
    assert!(
        ended.load(std::sync::atomic::Ordering::SeqCst),
        "the loop's end ended the watch, so the service returned"
    );

    let (application, watched, _ended) = watched_application();
    let run = HeadlessRun::start(application, flui_widgets::SizedBox::new(10.0, 10.0));
    run.run_owner_turn();
    let second = watched
        .recv_timeout(Duration::from_secs(5))
        .expect("the second run's service started");
    let window = run.open_windows().pop().expect("the main window is open");
    window.simulate_focus(true);
    run.run_owner_turn();
    assert_eq!(second.current(), Resumed, "the second run watches its own");
    assert_eq!(watch.current(), Detached, "the first run's stays ended");
    run.join().expect("the second run returns Ok");
}

#[test]
fn runner_teardown() {
    crate::run_table(
        "runner_teardown",
        &[
            (
                "closing_the_last_window_returns_ok",
                closing_the_last_window_returns_ok,
            ),
            ("a_program_quit_returns_ok", a_program_quit_returns_ok),
            (
                "joining_a_running_loop_tears_it_down",
                joining_a_running_loop_tears_it_down,
            ),
            (
                "a_session_end_with_nothing_to_save_proceeds",
                a_session_end_with_nothing_to_save_proceeds,
            ),
            (
                "a_service_watches_the_application_pause_and_resume",
                a_service_watches_the_application_pause_and_resume,
            ),
            (
                "teardown_panic_flushes_the_registry_before_resuming",
                teardown_panic_flushes_the_registry_before_resuming,
            ),
            (
                "closing_during_composition_commits_before_detached",
                closing_during_composition_commits_before_detached,
            ),
            (
                "a_session_end_query_asks_each_window_guard",
                a_session_end_query_asks_each_window_guard,
            ),
            (
                "a_cancelled_logoff_withdraws_only_the_session_entry",
                a_cancelled_logoff_withdraws_only_the_session_entry,
            ),
            (
                "a_session_end_with_a_checked_out_runtime_calls_no_user_code",
                a_session_end_with_a_checked_out_runtime_calls_no_user_code,
            ),
            (
                "a_session_end_asks_the_handler_before_the_guard",
                a_session_end_asks_the_handler_before_the_guard,
            ),
            (
                "a_refused_session_end_is_released_when_its_window_closes",
                a_refused_session_end_is_released_when_its_window_closes,
            ),
            (
                "a_refused_session_end_is_released_when_an_earlier_close_carries_out",
                a_refused_session_end_is_released_when_an_earlier_close_carries_out,
            ),
            (
                "session_end_commits_composition_before_the_flush",
                session_end_commits_composition_before_the_flush,
            ),
            (
                "a_notify_only_session_end_leaves_the_application_running",
                a_notify_only_session_end_leaves_the_application_running,
            ),
            (
                "a_repeated_session_end_query_does_not_release_the_session",
                a_repeated_session_end_query_does_not_release_the_session,
            ),
            (
                "a_refused_session_end_is_released_by_an_explicit_close",
                a_refused_session_end_is_released_by_an_explicit_close,
            ),
            (
                "a_window_closed_during_the_query_does_not_hold_the_session",
                a_window_closed_during_the_query_does_not_hold_the_session,
            ),
            (
                "a_notice_subscriber_panic_never_leaves_the_handler",
                a_notice_subscriber_panic_never_leaves_the_handler,
            ),
            (
                "dispose_panic_on_last_window_close_resumes_after_flush",
                dispose_panic_on_last_window_close_resumes_after_flush,
            ),
            (
                "capture_drop_panic_keeps_the_first_failure_and_still_flushes",
                capture_drop_panic_keeps_the_first_failure_and_still_flushes,
            ),
            (
                "a_panicking_tap_handler_reports_once_and_the_next_tap_works",
                a_panicking_tap_handler_reports_once_and_the_next_tap_works,
            ),
            (
                "a_panicking_post_frame_callback_reports_once_and_the_next_frame_builds",
                a_panicking_post_frame_callback_reports_once_and_the_next_frame_builds,
            ),
            (
                "a_session_end_handler_panic_refuses",
                a_session_end_handler_panic_refuses,
            ),
            (
                "session_end_with_a_checked_out_runtime_writes_registry_bytes_and_calls_no_user_code",
                session_end_with_a_checked_out_runtime_writes_registry_bytes_and_calls_no_user_code,
            ),
            (
                "session_end_during_a_write_writes_the_latest_registry_bytes",
                session_end_during_a_write_writes_the_latest_registry_bytes,
            ),
            (
                "session_end_never_blocks_for_work_in_progress",
                session_end_never_blocks_for_work_in_progress,
            ),
            (
                "a_blocked_store_keeps_frames_and_input_live",
                a_blocked_store_keeps_frames_and_input_live,
            ),
        ],
    );
}

/// Panics when dropped, as an application value whose destructor fails.
struct PanicsOnDrop(&'static str);

impl Drop for PanicsOnDrop {
    fn drop(&mut self) {
        panic!("{}", self.0);
    }
}

/// A destructor that panics at the exit is terminal: the exit still writes
/// the flush registry, stops the services and pools, and only then resumes
/// the panic, which ends the process with 101 and the panic's text
/// (ADR-0258 §2, §3).
pub(crate) fn teardown_panic_flushes_the_registry_before_resuming() {
    let capture = PanicsOnDrop("the factory's capture failed to drop");
    let application = Application::new();
    let run = HeadlessRun::start_resident(application, move |_| -> flui_widgets::Text {
        let _held = &capture;
        panic!("no main window is opened")
    });

    let report = run.join().expect("a terminal panic is no run error");
    assert_eq!(
        report.exit,
        RunExit::Panicked {
            message: "the factory's capture failed to drop".to_owned()
        }
    );
    assert_eq!(report.code(), flui_app::testing::EXIT_CODE_PANIC);
    assert_eq!(
        report.teardown, TEARDOWN_ORDER,
        "every exit step, the flush first among the framework's, ran before the panic resumed"
    );
}

/// Names the row a child process of this test binary runs.
const CHILD_CASE: &str = "FLUI_RUNNER_CHILD_CASE";

/// Blocks forever when dropped, as an application destructor that waits on
/// something that never comes.
struct BlocksForever;

impl Drop for BlocksForever {
    fn drop(&mut self) {
        loop {
            std::thread::park();
        }
    }
}

/// An application destructor that never returns cannot hold the process: the
/// exit watchdog ends it with `EXIT_CODE_HUNG` (ADR-0258 §7). Runs in the
/// child; the parent reads the code.
fn a_blocking_destructor_ends_the_process_with_the_hung_code() {
    let blocker = BlocksForever;
    let ready = Rc::new(RefCell::new(None));
    let installed = Rc::clone(&ready);
    let application = Application::new().on_ready(move |handle, _| {
        installed.replace(Some(handle.clone()));
    });
    let run = HeadlessRun::start_resident(application, move |_| -> flui_widgets::Text {
        let _held = &blocker;
        panic!("no main window is opened")
    });
    // The main window's shutdown drops the factory, and with it the blocker.
    let _ = run.join();
    panic!("the exit returned past a destructor that never returns");
}

/// Rows whose outcome is the process's exit code, each run in a child
/// process of this test binary.
#[test]
fn runner_exit_codes() {
    if let Ok(case) = std::env::var(CHILD_CASE) {
        match case.as_str() {
            "a_blocking_destructor_ends_the_process_with_the_hung_code" => {
                a_blocking_destructor_ends_the_process_with_the_hung_code();
            }
            other => panic!("no child row named {other}"),
        }
        return;
    }
    let started = Instant::now();
    let mut child = std::process::Command::new(std::env::current_exe().expect("test executable"))
        .args([
            "--exact",
            "runner_teardown::runner_exit_codes",
            "--nocapture",
        ])
        .env(
            CHILD_CASE,
            "a_blocking_destructor_ends_the_process_with_the_hung_code",
        )
        .env("RUST_BACKTRACE", "0")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("the child test process starts");
    // Past this the child is taken as hung: the old exit never ended.
    let limit = Duration::from_secs(30);
    let status = loop {
        if let Some(status) = child.try_wait().expect("the child's status") {
            break status;
        }
        if started.elapsed() > limit {
            child.kill().expect("the hung child is killed");
            child.wait().expect("the killed child is reaped");
            panic!("the child's exit still ran after {limit:?}");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let took = started.elapsed();
    assert_eq!(
        status.code(),
        Some(flui_app::EXIT_CODE_HUNG),
        "the child ended {status:?} after {took:?}"
    );
    // Fifteen seconds of watchdog, one of slack and the child's start.
    assert!(
        took < Duration::from_secs(18),
        "the watchdog ended the exit after {took:?}"
    );
}

/// What a [`ComposingField`] saw of its store when its window's Detached
/// arrived: whether it was still composing, and its text.
type SeenAtDetached = Rc<RefCell<Option<(bool, String)>>>;

/// A field that attaches `store` to its window's text input and records the
/// store as its window's Detached observer sees it.
#[derive(Clone)]
struct ComposingField {
    store: Rc<flui_interaction::testing::InMemoryTextStore>,
    seen: SeenAtDetached,
    /// The loop of the run, when the test asks whether it still ran at
    /// Detached; what it answered then.
    loop_at_detached: Option<(
        flui_native::testing::HeadlessOwnerTurns,
        Rc<std::cell::Cell<Option<bool>>>,
    )>,
    /// How long the field's session-end notice subscriber blocks.
    notice_delay: Duration,
}

struct ComposingFieldState {
    field: ComposingField,
    token: Option<flui_interaction::text_input::ClientToken>,
    subscription: Option<flui_view::LifecycleSubscription>,
    notices: Option<flui_view::HostNoticeSubscription>,
}

impl flui_view::StatefulView for ComposingField {
    type State = ComposingFieldState;

    fn create_state(&self, _ctx: &dyn flui_view::LifecycleContext) -> Self::State {
        ComposingFieldState {
            field: self.clone(),
            token: None,
            subscription: None,
            notices: None,
        }
    }
}

impl flui_view::ViewState<ComposingField> for ComposingFieldState {
    fn init_state(&mut self, ctx: &dyn flui_view::LifecycleContext) {
        let store: Rc<dyn flui_platform::text::store::TextStore> = self.field.store.clone();
        self.token = Some(
            ctx.text_input_handle()
                .expect("the window takes text input")
                .attach(flui_interaction::text_input::TextInputClient::new(store))
                .expect("the field attaches"),
        );
        let (store, seen) = (Rc::clone(&self.field.store), Rc::clone(&self.field.seen));
        let at_detached = self.field.loop_at_detached.clone();
        let (_, subscription) = ctx
            .lifecycle_handle()
            .expect("a bound lifecycle")
            .subscribe(move |state| {
                if state == flui_view::AppLifecycleState::Detached {
                    seen.replace(Some((store.composition().is_some(), store.text())));
                    if let Some((turns, running)) = &at_detached {
                        running.set(Some(turns.is_running()));
                    }
                }
            })
            .expect("the lifecycle is open");
        self.subscription = Some(subscription);
        let delay = self.field.notice_delay;
        self.notices = Some(
            ctx.lifecycle_handle()
                .expect("a bound lifecycle")
                .subscribe_notices(move |notice| {
                    if matches!(notice, flui_platform::HostNotice::SessionEnded) {
                        std::thread::sleep(delay);
                    }
                })
                .expect("the lifecycle is open"),
        );
    }

    fn build(
        &self,
        _view: &ComposingField,
        _ctx: &dyn flui_view::BuildContext,
    ) -> impl flui_view::IntoView {
        flui_widgets::SizedBox::square(10.0)
    }
}

impl flui_view::View for ComposingField {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateful(self)
    }
}

/// R21: a window closed while its focused field composes commits the
/// composition, keeping its text, before the window's Detached observers
/// run, so what they save holds the preedit as text (ADR-0142 item 4).
///
/// Red-check: drop the commit from the owner's close, and the observer sees the store still
/// composing.
/// ```diff
/// /crates/flui-runtime/src/ui_runtime/presentation_lifecycle.rs
/// -        if let Some(presentation) = self.presentations.get(id) {
/// -            presentation.text_input().complete_composition();
/// -        }
/// @@
///                      self.contain_lifecycle_step(&mut first_panic, || {
/// -                        presentation.text_input().complete_composition();
/// ```
pub(crate) fn closing_during_composition_commits_before_detached() {
    use flui_platform::text::store::{
        Composition, LockGrant, LockOutcome, LockTiming, TextStore,
        utf16::{Utf16Offset, Utf16Range},
    };

    let store = flui_interaction::testing::InMemoryTextStore::new("ab");
    let seen: SeenAtDetached = Rc::new(RefCell::new(None));
    let field = ComposingField {
        store: Rc::clone(&store),
        seen: Rc::clone(&seen),
        loop_at_detached: None,
        notice_delay: Duration::ZERO,
    };
    let application =
        Application::new().config(AppConfig::new().exit_policy(ExitPolicy::OnLastWindowClosed));
    let platform = flui_native::testing::HeadlessPlatform::new().with_text_store_host(|| {
        flui_testing::text_store_host::RecordingTextStoreHost::new()
            as Rc<dyn flui_platform::text::store::TextStoreHost>
    });
    let run = HeadlessRun::start_on(application, field, platform);
    run.run_owner_turn();
    let composing = Composition {
        range: Utf16Range::try_new(Utf16Offset::new(2), Utf16Offset::new(4)).expect("ordered"),
        hides_caret: false,
    };
    assert_eq!(
        store.request_lock(
            LockGrant::read_write(move |session| {
                session.insert_at_selection("東京").expect("in range");
                session.set_composition(Some(composing)).expect("in range");
            }),
            LockTiming::Sync,
        ),
        Ok(LockOutcome::Granted)
    );
    assert_eq!(store.composition(), Some(composing), "precondition");

    let windows = run.open_windows();
    assert_eq!(windows.len(), 1);
    assert!(windows[0].simulate_close(), "the application lets it close");
    run.run_owner_turn();

    assert_eq!(
        *seen.borrow(),
        Some((false, "ab東京".to_owned())),
        "Detached saw the composition committed, its text kept"
    );
    run.join().expect("the close returns Ok");
}

/// Which hold a [`GuardedView`] takes on its window's close.
#[derive(Clone, Copy, Debug)]
enum HoldOn {
    Nothing,
    /// [`flui_view::CloseGuard::hold`]: work that finishes by itself.
    Work,
    /// [`flui_view::CloseGuard::require_decision`]: a state only the user
    /// resolves.
    Decision,
}

/// What a [`GuardedView`] shares with its test.
#[derive(Default)]
struct Guarded {
    guard: Option<flui_view::CloseGuard>,
    hold: Option<flui_view::CloseHold>,
    rebuild: Option<flui_view::RebuildHandle>,
    /// Run once from the next `build`, while the window's UI runtime is
    /// checked out to its frame.
    during_build: Option<Box<dyn FnOnce()>>,
}

/// A window root that takes its close guard and the hold `hold_on` names.
#[derive(Clone)]
struct GuardedView {
    hold_on: HoldOn,
    shared: Rc<RefCell<Guarded>>,
}

struct GuardedViewState(GuardedView);

impl flui_view::StatefulView for GuardedView {
    type State = GuardedViewState;

    fn create_state(&self, _ctx: &dyn flui_view::LifecycleContext) -> Self::State {
        GuardedViewState(self.clone())
    }
}

impl flui_view::ViewState<GuardedView> for GuardedViewState {
    fn init_state(&mut self, ctx: &dyn flui_view::LifecycleContext) {
        let guard = ctx
            .close_guard()
            .expect("a runner window has a close guard");
        let hold = match self.0.hold_on {
            HoldOn::Nothing => None,
            HoldOn::Work => Some(guard.hold()),
            HoldOn::Decision => Some(guard.require_decision()),
        };
        let mut shared = self.0.shared.borrow_mut();
        shared.guard = Some(guard);
        shared.hold = hold;
        shared.rebuild = Some(ctx.rebuild_handle());
    }

    fn build(
        &self,
        _view: &GuardedView,
        _ctx: &dyn flui_view::BuildContext,
    ) -> impl flui_view::IntoView {
        let during = self.0.shared.borrow_mut().during_build.take();
        if let Some(during) = during {
            during();
        }
        flui_widgets::SizedBox::square(10.0)
    }
}

impl flui_view::View for GuardedView {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateful(self)
    }
}

/// A run whose main window is a [`GuardedView`] holding `hold_on`, mounted,
/// with the platform's session-end reports.
fn guarded_run(
    hold_on: HoldOn,
) -> (
    flui_app::testing::HeadlessRunHandle,
    flui_native::testing::HeadlessHostEvents,
    Rc<RefCell<Guarded>>,
) {
    guarded_run_with(hold_on, AppConfig::new())
}

/// [`guarded_run`] with `config`'s close-request handler.
fn guarded_run_with(
    hold_on: HoldOn,
    config: AppConfig,
) -> (
    flui_app::testing::HeadlessRunHandle,
    flui_native::testing::HeadlessHostEvents,
    Rc<RefCell<Guarded>>,
) {
    let shared = Rc::new(RefCell::new(Guarded::default()));
    let view = GuardedView {
        hold_on,
        shared: Rc::clone(&shared),
    };
    let application = Application::new().config(config.exit_policy(ExitPolicy::OnLastWindowClosed));
    let platform = flui_native::testing::HeadlessPlatform::new();
    let events = platform.host_events();
    let run = HeadlessRun::start_on(application, view, platform);
    run.run_owner_turn();
    assert!(shared.borrow().guard.is_some(), "the window is mounted");
    (run, events, shared)
}

/// The reason of the close the window's guard has recorded first, if any.
fn pending_reason(shared: &RefCell<Guarded>) -> Option<flui_view::CloseReason> {
    shared
        .borrow()
        .guard
        .as_ref()
        .expect("mounted")
        .pending()
        .map(|pending| pending.reason())
}

/// A session-end query asks every window's guard with
/// `CloseReason::SessionEnd` (ADR-0260 §1): a hold for work that finishes by
/// itself lets the session end, since the flush writes what it protects; a
/// hold that waits for the user's decision blocks it and records the close.
///
/// Red-check: answer the query from the notice alone; the decision hold's row proceeds and records
/// nothing.
/// ```diff
/// /crates/flui-runtime/src/owner_turn/session_end.rs
/// -        self.refuse(host, &request);
/// ```
pub(crate) fn a_session_end_query_asks_each_window_guard() {
    for (hold_on, answer, recorded) in [
        (HoldOn::Nothing, SessionEndAnswer::Proceed, None),
        (HoldOn::Work, SessionEndAnswer::Proceed, None),
        (
            HoldOn::Decision,
            SessionEndAnswer::Block,
            Some(flui_view::CloseReason::SessionEnd),
        ),
    ] {
        let (run, _events, shared) = guarded_run(hold_on);
        assert_eq!(
            run.end_session(SessionEndPhase::Query),
            answer,
            "{hold_on:?}"
        );
        assert_eq!(pending_reason(&shared), recorded, "{hold_on:?}");
        run.end_session(SessionEndPhase::Cancelled);
        let hold = shared.borrow_mut().hold.take();
        drop(hold);
        run.join().expect("the run returns Ok");
    }
}

/// A cancelled log-off withdraws the session-end close the query recorded,
/// and nothing else: a close the user asked for earlier stays pending
/// (ADR-0260 §2).
pub(crate) fn a_cancelled_logoff_withdraws_only_the_session_entry() {
    let (run, _events, shared) = guarded_run(HoldOn::Decision);
    let windows = run.open_windows();
    assert!(!windows[0].simulate_close(), "the decision hold keeps it");
    run.run_owner_turn();
    assert_eq!(
        run.end_session(SessionEndPhase::Query),
        SessionEndAnswer::Block
    );
    run.end_session(SessionEndPhase::Cancelled);
    run.run_owner_turn();

    let pending = shared
        .borrow()
        .guard
        .as_ref()
        .expect("mounted")
        .pending()
        .expect("the user's close stays pending");
    assert_eq!(pending.reason(), flui_view::CloseReason::User);
    pending.stay_open().expect("the user's close is current");
    assert_eq!(
        pending_reason(&shared),
        None,
        "the session end's close was withdrawn"
    );
    let hold = shared.borrow_mut().hold.take();
    drop(hold);
    run.join().expect("the run returns Ok");
}

/// A session end that arrives while a window's UI runtime is checked out (a
/// nested native loop inside its frame) asks none of its code: the runtime
/// counts as letting the session end, and its guard records nothing
/// (ADR-0260 §1). Asked again once the frame is over, the same hold blocks.
///
/// Red-check: ask a checked-out runtime as well; the query from inside the frame blocks and records
/// the session end.
/// ```diff
/// src/app/runner/host.rs
/// -                    .is_ok_and(|status| !status.checked_out)
/// +                    .is_ok()
/// ```
pub(crate) fn a_session_end_with_a_checked_out_runtime_calls_no_user_code() {
    let (run, events, shared) = guarded_run(HoldOn::Decision);
    let inside = Rc::new(RefCell::new(None));
    let answered = Rc::clone(&inside);
    let state = Rc::clone(&shared);
    shared.borrow_mut().during_build = Some(Box::new(move || {
        let answer = events.session_end(SessionEndPhase::Query);
        answered.replace(Some((answer, pending_reason(&state))));
    }));
    let rebuild = shared.borrow().rebuild.clone().expect("mounted");
    rebuild.schedule(flui_view::RebuildReason::StateChange);
    run.run_owner_turn();
    assert_eq!(
        inside.take(),
        Some((SessionEndAnswer::Proceed, None)),
        "the checked-out runtime was not asked"
    );

    run.end_session(SessionEndPhase::Cancelled);
    assert_eq!(
        run.end_session(SessionEndPhase::Query),
        SessionEndAnswer::Block,
        "back in its slot, the runtime is asked"
    );
    run.end_session(SessionEndPhase::Cancelled);
    let hold = shared.borrow_mut().hold.take();
    drop(hold);
    run.join().expect("the run returns Ok");
}

/// A session-end query asks the window's close handler before its guard
/// (ADR-0260 §1), so a handler can start the save or put up the decision even
/// while a decision hold refuses.
///
/// Red-check: consult the guard first; a decision hold refuses before the handler is asked, and the
/// handler hears nothing.
/// ```diff
/// /crates/flui-runtime/src/owner_turn/close.rs
/// -        if reason != CloseReason::SessionEnd && refused_by_guard(&guard) {
/// +        if refused_by_guard(&guard) {
/// ```
pub(crate) fn a_session_end_asks_the_handler_before_the_guard() {
    let asked = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = std::sync::Arc::clone(&asked);
    let handler = flui_app::CloseRequestHandler::new(move |request| {
        assert_eq!(request.reason(), flui_view::CloseReason::SessionEnd);
        counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        flui_app::CloseResponse::Close
    });
    let (run, _events, shared) = guarded_run_with(
        HoldOn::Decision,
        AppConfig::new().close_request_handler(handler),
    );
    assert_eq!(
        run.end_session(SessionEndPhase::Query),
        SessionEndAnswer::Block,
        "the decision hold still refuses"
    );
    assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 1);
    run.end_session(SessionEndPhase::Cancelled);
    let hold = shared.borrow_mut().hold.take();
    drop(hold);
    run.join().expect("the run returns Ok");
}

/// A window that refused a session end holds it until the window carries the
/// close out: then, with nothing else holding it, the platform is released
/// (ADR-0260 §1, §6).
///
/// Red-check: take no block on the session end's request for a refusal, and the query proceeds.
/// ```diff
/// /crates/flui-runtime/src/owner_turn/session_end.rs
/// -                Ok(block) => self.book.borrow_mut().refusals.push((address, block)),
/// +                Ok(block) => drop(block),
/// ```
pub(crate) fn a_refused_session_end_is_released_when_its_window_closes() {
    let (run, events, shared) = guarded_run(HoldOn::Decision);
    assert_eq!(
        run.end_session(SessionEndPhase::Query),
        SessionEndAnswer::Block
    );
    run.run_owner_turn();
    assert_eq!(events.session_end_releases(), 0, "the window still refuses");

    let pending = shared
        .borrow()
        .guard
        .as_ref()
        .expect("mounted")
        .pending()
        .expect("the session end's close is pending");
    assert_eq!(pending.reason(), flui_view::CloseReason::SessionEnd);
    pending
        .discard_and_close()
        .expect("the session end's close is current");
    run.run_owner_turn();
    assert_eq!(
        events.session_end_releases(),
        1,
        "the carried-out close released the session end"
    );
    run.end_session(SessionEndPhase::Ending);
    let hold = shared.borrow_mut().hold.take();
    drop(hold);
    run.join().expect("the run returns Ok");
}

/// A window whose user close was already pending when it refused the
/// session end releases the session when its decision carries that earlier
/// close out: the window is gone, whichever record the guard reports
/// (ADR-0260 §1).
///
/// The guard's settlement and the window's own close each release the refusal, whichever record
/// was carried out.
pub(crate) fn a_refused_session_end_is_released_when_an_earlier_close_carries_out() {
    let (run, events, shared) = guarded_run(HoldOn::Decision);
    let windows = run.open_windows();
    assert!(
        !windows[0].simulate_close(),
        "the decision keeps the window"
    );
    assert_eq!(pending_reason(&shared), Some(flui_view::CloseReason::User));
    assert_eq!(
        run.end_session(SessionEndPhase::Query),
        SessionEndAnswer::Block
    );
    run.run_owner_turn();
    assert_eq!(events.session_end_releases(), 0, "the window still refuses");

    let hold = shared.borrow_mut().hold.take();
    drop(hold);
    run.run_owner_turn();
    assert_eq!(
        events.session_end_releases(),
        1,
        "the user's close carried out released the session end"
    );
    run.join().expect("the run returns Ok");
}

/// The session's end commits a field's composition and tells its Detached
/// observers before the flush writes, so what they publish holds the
/// preedit as text (ADR-0260 §3).
///
/// Red-check: skip the close delivery in the ending phase, and the observer hears Detached only from
/// the teardown its quit starts.
/// ```diff
/// src/app/runner/host.rs
/// -        super::owner_dispatch::deliver_session_end_close(may_start);
/// +        let _ = may_start;
/// ```
pub(crate) fn session_end_commits_composition_before_the_flush() {
    use flui_platform::text::store::{
        Composition, LockGrant, LockOutcome, LockTiming, TextStore,
        utf16::{Utf16Offset, Utf16Range},
    };

    let store = flui_interaction::testing::InMemoryTextStore::new("ab");
    let seen: SeenAtDetached = Rc::new(RefCell::new(None));
    let platform = flui_native::testing::HeadlessPlatform::new().with_text_store_host(|| {
        flui_testing::text_store_host::RecordingTextStoreHost::new()
            as Rc<dyn flui_platform::text::store::TextStoreHost>
    });
    let running = Rc::new(std::cell::Cell::new(None));
    let field = ComposingField {
        store: Rc::clone(&store),
        seen: Rc::clone(&seen),
        loop_at_detached: Some((platform.owner_turns(), Rc::clone(&running))),
        notice_delay: Duration::ZERO,
    };
    let application =
        Application::new().config(AppConfig::new().exit_policy(ExitPolicy::OnLastWindowClosed));
    let run = HeadlessRun::start_on(application, field, platform);
    run.run_owner_turn();
    let composing = Composition {
        range: Utf16Range::try_new(Utf16Offset::new(2), Utf16Offset::new(4)).expect("ordered"),
        hides_caret: false,
    };
    assert_eq!(
        store.request_lock(
            LockGrant::read_write(move |session| {
                session.insert_at_selection("東京").expect("in range");
                session.set_composition(Some(composing)).expect("in range");
            }),
            LockTiming::Sync,
        ),
        Ok(LockOutcome::Granted)
    );

    run.end_session(SessionEndPhase::Ending);
    assert_eq!(
        *seen.borrow(),
        Some((false, "ab東京".to_owned())),
        "Detached saw the composition committed before the phase returned"
    );
    assert_eq!(
        running.get(),
        Some(true),
        "Detached came from the session end's delivery, before its quit"
    );
    run.join().expect("the session end returns Ok");
}

/// On a platform that only tells (an Android stop, a web pagehide), the
/// session's end writes what the documents published but leaves the
/// application up: the user may come back to the same windows, so they hear
/// no Detached and the loop does not quit (ADR-0260 §3).
///
/// Red-check: deliver the close and ask the loop to quit whatever the platform's support, and the
/// observer hears Detached.
/// ```diff
/// /crates/flui-runtime/src/owner_turn/session_end.rs
/// -    let ends_application = matches!(
/// -        support,
/// -        Some(SessionEndSupport::Hold | SessionEndSupport::Delay { .. })
/// -    );
/// +    let ends_application = true;
/// ```
pub(crate) fn a_notify_only_session_end_leaves_the_application_running() {
    let seen: SeenAtDetached = Rc::new(RefCell::new(None));
    let field = ComposingField {
        store: flui_interaction::testing::InMemoryTextStore::new("ab"),
        seen: Rc::clone(&seen),
        loop_at_detached: None,
        notice_delay: Duration::ZERO,
    };
    let application =
        Application::new().config(AppConfig::new().exit_policy(ExitPolicy::OnLastWindowClosed));
    let platform = flui_native::testing::HeadlessPlatform::new()
        .with_session_end_support(flui_platform::SessionEndSupport::NotifyOnly)
        .with_text_store_host(|| {
            flui_testing::text_store_host::RecordingTextStoreHost::new()
                as Rc<dyn flui_platform::text::store::TextStoreHost>
        });
    let run = HeadlessRun::start_on(application, field, platform);
    run.run_owner_turn();

    assert_eq!(
        run.end_session(SessionEndPhase::Ending),
        SessionEndAnswer::Proceed
    );
    run.run_owner_turn();
    assert!(
        run.is_running(),
        "the application stays up for the user's return"
    );
    assert_eq!(*seen.borrow(), None, "no window heard Detached");

    let windows = run.open_windows();
    assert_eq!(windows.len(), 1, "the window is still open");
    assert!(windows[0].simulate_close(), "the application lets it close");
    run.run_owner_turn();
    run.join()
        .expect("closing the window afterwards returns Ok");
}

/// How long the session end's notice subscriber blocks in
/// [`session_end_skips_detached_once_the_notice_spent_the_margin`]: past the
/// moment less than one second of the budget remains.
const SPENT_MARGIN: Duration = Duration::from_millis(2_500);

/// A session-end notice subscriber that spends the margin for application code
/// keeps the close delivery from starting: the flush still has the rest of
/// the budget (ADR-0260 §3).
///
/// Red-check: check the margin only before the notice, and the field's Detached observer runs while
/// the loop still runs.
/// ```diff
/// /crates/flui-runtime/src/owner_turn/session_end.rs
/// -        caught.contain(|| host.close_for_session_end(&margin_left));
/// +        caught.contain(|| host.close_for_session_end(&|| true));
/// ```
pub(crate) fn session_end_skips_detached_once_the_notice_spent_the_margin() {
    let seen: SeenAtDetached = Rc::new(RefCell::new(None));
    let platform = flui_native::testing::HeadlessPlatform::new().with_text_store_host(|| {
        flui_testing::text_store_host::RecordingTextStoreHost::new()
            as Rc<dyn flui_platform::text::store::TextStoreHost>
    });
    let running = Rc::new(std::cell::Cell::new(None));
    let field = ComposingField {
        store: flui_interaction::testing::InMemoryTextStore::new("ab"),
        seen: Rc::clone(&seen),
        loop_at_detached: Some((platform.owner_turns(), Rc::clone(&running))),
        notice_delay: SPENT_MARGIN,
    };
    let application =
        Application::new().config(AppConfig::new().exit_policy(ExitPolicy::OnLastWindowClosed));
    let run = HeadlessRun::start_on(application, field, platform);
    run.run_owner_turn();

    run.end_session(SessionEndPhase::Ending);
    assert_eq!(
        running.get(),
        Some(false),
        "Detached came only from the teardown the quit started, not from the \
         session end's delivery"
    );
    run.join().expect("the session end returns Ok");
}

/// A second session-end query while a window still refuses the first one
/// replaces it without telling the platform the session was released: the
/// displaced request's blocks drop, but the platform waits on the new one
/// (ADR-0260 §1).
///
/// Red-check: let the displaced request's release reach the platform, and it counts one release
/// while the window still refuses.
/// ```diff
/// /crates/flui-runtime/src/owner_turn/session_end.rs
/// -            if live.get() {
/// +            if true || live.get() {
/// ```
pub(crate) fn a_repeated_session_end_query_does_not_release_the_session() {
    let (run, events, shared) = guarded_run(HoldOn::Decision);
    for _ in 0..2 {
        assert_eq!(
            run.end_session(SessionEndPhase::Query),
            SessionEndAnswer::Block
        );
        run.run_owner_turn();
    }
    assert_eq!(
        events.session_end_releases(),
        0,
        "the window still refuses the session end"
    );
    run.end_session(SessionEndPhase::Cancelled);
    let hold = shared.borrow_mut().hold.take();
    drop(hold);
    run.join().expect("the run returns Ok");
}

/// What a [`SlowDetached`] blocks on.
#[derive(Clone, Copy, PartialEq)]
enum SlowOn {
    /// Its window's Detached observer.
    Detached,
    /// Its subscriber to `HostNotice::SessionEnded`.
    SessionEnded,
}

/// A window root whose observer of `slow_on` records whether the loop still
/// ran and then blocks for `delay`, as a slow save does.
#[derive(Clone)]
struct SlowDetached {
    turns: flui_native::testing::HeadlessOwnerTurns,
    running: Rc<std::cell::Cell<Option<bool>>>,
    delay: Duration,
    slow_on: SlowOn,
}

struct SlowDetachedState {
    root: SlowDetached,
    subscription: Option<flui_view::LifecycleSubscription>,
    notices: Option<flui_view::HostNoticeSubscription>,
}

impl flui_view::StatefulView for SlowDetached {
    type State = SlowDetachedState;

    fn create_state(&self, _ctx: &dyn flui_view::LifecycleContext) -> Self::State {
        SlowDetachedState {
            root: self.clone(),
            subscription: None,
            notices: None,
        }
    }
}

impl flui_view::ViewState<SlowDetached> for SlowDetachedState {
    fn init_state(&mut self, ctx: &dyn flui_view::LifecycleContext) {
        let root = self.root.clone();
        let (_, subscription) = ctx
            .lifecycle_handle()
            .expect("a bound lifecycle")
            .subscribe(move |state| {
                if root.slow_on == SlowOn::Detached
                    && state == flui_view::AppLifecycleState::Detached
                    && root.running.get().is_none()
                {
                    root.running.set(Some(root.turns.is_running()));
                    std::thread::sleep(root.delay);
                }
            })
            .expect("the lifecycle is open");
        self.subscription = Some(subscription);
        let root = self.root.clone();
        self.notices = Some(
            ctx.lifecycle_handle()
                .expect("a bound lifecycle")
                .subscribe_notices(move |notice| {
                    if root.slow_on == SlowOn::SessionEnded
                        && matches!(notice, flui_platform::HostNotice::SessionEnded)
                        && root.running.get().is_none()
                    {
                        root.running.set(Some(root.turns.is_running()));
                        std::thread::sleep(root.delay);
                    }
                })
                .expect("the lifecycle is open"),
        );
    }

    fn build(
        &self,
        _view: &SlowDetached,
        _ctx: &dyn flui_view::BuildContext,
    ) -> impl flui_view::IntoView {
        flui_widgets::SizedBox::square(10.0)
    }
}

impl flui_view::View for SlowDetached {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateful(self)
    }
}

/// A slow observer in one UI runtime keeps the next runtime's code from
/// starting once less than the margin is left, for the session-ended notice
/// and for the Detached delivery alike: the flush keeps the rest of the
/// budget (ADR-0260 §3).
///
/// Red-check: check the margin only once before each delivery, and both windows' observers run
/// while the loop still runs.
/// ```diff
/// /crates/flui-runtime/src/owner_turn/session_end.rs
/// -    let _delivery = deliver_contained(host, &HostNotice::SessionEnded, &margin_left);
/// +    let once = margin_left();
/// +    let _delivery = deliver_contained(host, &HostNotice::SessionEnded, &|| once);
///      if ends_application {
///          let mut caught = FirstPanic::new();
/// -        caught.contain(|| host.close_for_session_end(&margin_left));
/// +        let once = margin_left();
/// +        caught.contain(|| host.close_for_session_end(&|| once));
/// ```
pub(crate) fn a_slow_observer_stops_the_session_end_delivery() {
    for slow_on in [SlowOn::SessionEnded, SlowOn::Detached] {
        let platform = flui_native::testing::HeadlessPlatform::new();
        let windows: [Rc<std::cell::Cell<Option<bool>>>; 2] = Default::default();
        let root = |running: &Rc<std::cell::Cell<Option<bool>>>| SlowDetached {
            turns: platform.owner_turns(),
            running: Rc::clone(running),
            delay: SPENT_MARGIN,
            slow_on,
        };
        let (first, second) = (root(&windows[0]), root(&windows[1]));
        let application = Application::new()
            .config(AppConfig::new().exit_policy(ExitPolicy::OnLastWindowClosed))
            .on_ready(move |_, windows| {
                windows
                    .expect("the desktop runner hands on_ready the capability")
                    .open(NewWindow::new(), second)
                    .expect("the runner admits the open")
                    .detach();
            });
        let run = HeadlessRun::start_on(application, first, platform);
        run.run_owner_turn();
        run.run_owner_turn();
        assert_eq!(run.open_windows().len(), 2, "both windows are open");

        run.end_session(SessionEndPhase::Ending);
        let started = windows
            .iter()
            .filter(|running| running.get() == Some(true))
            .count();
        assert_eq!(
            started,
            1,
            "only the first window's {} observer ran within the margin",
            if slow_on == SlowOn::Detached {
                "Detached"
            } else {
                "SessionEnded"
            }
        );
        run.join().expect("the session end returns Ok");
    }
}

/// A window whose handler refused the session end and that the application
/// then closes itself, with `request_presentation_close` once its save is
/// done, no longer holds the session (ADR-0260 §1).
///
/// Red-check: release a refusal only from the guard's settlement, and the platform stays held after
/// the window closed.
/// ```diff
/// src/app/runner/owner_dispatch.rs
/// -    super::host::release_session_end_refusal(dispatcher.address);
/// ```
pub(crate) fn a_refused_session_end_is_released_by_an_explicit_close() {
    let refused = std::rc::Rc::new(std::cell::Cell::new(None));
    let seen = std::rc::Rc::clone(&refused);
    let handler = flui_app::CloseRequestHandler::new(move |request| {
        seen.set(Some(request.address()));
        flui_app::CloseResponse::KeepOpen
    });
    let (run, events, _shared) = guarded_run_with(
        HoldOn::Nothing,
        AppConfig::new().close_request_handler(handler),
    );
    assert_eq!(
        run.end_session(SessionEndPhase::Query),
        SessionEndAnswer::Block
    );
    assert_eq!(events.session_end_releases(), 0, "the handler refused");

    let address = refused.get().expect("the handler was asked");
    flui_app::request_presentation_close(address).expect("the window closes");
    assert_eq!(
        events.session_end_releases(),
        1,
        "the closed window released the session end"
    );
    run.run_owner_turn();
    run.join().expect("the run returns Ok");
}

/// A close handler that panics on a session end refuses it, and the answer
/// is still given (ADR-0260 §1).
pub(crate) fn a_session_end_handler_panic_refuses() {
    let handler = flui_app::CloseRequestHandler::new(|_| panic!("the handler failed"));
    let (run, _events, _shared) = guarded_run_with(
        HoldOn::Nothing,
        AppConfig::new().close_request_handler(handler),
    );
    assert_eq!(
        run.end_session(SessionEndPhase::Query),
        SessionEndAnswer::Block,
        "the panicking handler refused the session end"
    );
    run.end_session(SessionEndPhase::Cancelled);
    run.join().expect("the run returns Ok");
}

/// A window that refused the session end and that a later window's handler
/// closes while the query still asks holds nothing: its refusal is recorded
/// before the next window is asked, so the close releases it and the query
/// proceeds (ADR-0260 §1).
///
/// Red-check: record the refusals only after every window was asked; the closed window's refusal is
/// installed afterwards and the query blocks.
/// ```diff
/// /crates/flui-runtime/src/owner_turn/session_end.rs
/// +        let mut late = Vec::new();
///          for address in host.askable_presentations() {
/// @@
/// -                Ok(block) => self.book.borrow_mut().refusals.push((address, block)),
/// +                Ok(block) => late.push((address, block)),
/// @@
/// +        self.book.borrow_mut().refusals.extend(late);
///          if let Some(payload) = caught.into_payload() {
///              report_contained(host, SessionEndStep::Query, payload);
/// ```
pub(crate) fn a_window_closed_during_the_query_does_not_hold_the_session() {
    let refused = std::rc::Rc::new(std::cell::Cell::new(None));
    let seen = std::rc::Rc::clone(&refused);
    let handler = flui_app::CloseRequestHandler::new(move |request| {
        match seen.get() {
            // The first window asked waits for its save.
            None => {
                seen.set(Some(request.address()));
                flui_app::CloseResponse::KeepOpen
            }
            // The next one finishes that save and closes the first window.
            Some(address) => {
                flui_app::request_presentation_close(address).expect("the first window closes");
                flui_app::CloseResponse::Close
            }
        }
    });
    let config = AppConfig::new()
        .close_request_handler(handler)
        .exit_policy(ExitPolicy::OnLastWindowClosed);
    // The window `on_ready` opens takes the application's handler too.
    let application = Application::new()
        .config(config)
        .on_ready(move |_, windows| {
            windows
                .expect("the desktop runner hands on_ready the capability")
                .open(NewWindow::new(), flui_widgets::SizedBox::square(10.0))
                .expect("the runner admits the open")
                .detach();
        });
    let run = HeadlessRun::start(application, flui_widgets::SizedBox::square(10.0));
    run.run_owner_turn();
    run.run_owner_turn();
    assert_eq!(run.open_windows().len(), 2, "both windows are open");

    assert_eq!(
        run.end_session(SessionEndPhase::Query),
        SessionEndAnswer::Proceed,
        "the only refusing window closed"
    );
    run.end_session(SessionEndPhase::Cancelled);
    run.run_owner_turn();
    run.join().expect("the run returns Ok");
}

/// A window root whose state records, when it is dropped, whether the loop
/// still ran, and whose session-ended subscriber blocks for `notice_delay`.
#[derive(Clone)]
struct TornDown {
    turns: flui_native::testing::HeadlessOwnerTurns,
    dropped: Rc<std::cell::Cell<Option<bool>>>,
    notice_delay: Duration,
}

struct TornDownState {
    root: TornDown,
    notices: Option<flui_view::HostNoticeSubscription>,
}

impl Drop for TornDownState {
    fn drop(&mut self) {
        self.root.dropped.set(Some(self.root.turns.is_running()));
    }
}

impl flui_view::StatefulView for TornDown {
    type State = TornDownState;

    fn create_state(&self, _ctx: &dyn flui_view::LifecycleContext) -> Self::State {
        TornDownState {
            root: self.clone(),
            notices: None,
        }
    }
}

impl flui_view::ViewState<TornDown> for TornDownState {
    fn init_state(&mut self, ctx: &dyn flui_view::LifecycleContext) {
        let delay = self.root.notice_delay;
        self.notices = Some(
            ctx.lifecycle_handle()
                .expect("a bound lifecycle")
                .subscribe_notices(move |notice| {
                    if matches!(notice, flui_platform::HostNotice::SessionEnded) {
                        std::thread::sleep(delay);
                    }
                })
                .expect("the lifecycle is open"),
        );
    }

    fn build(
        &self,
        _view: &TornDown,
        _ctx: &dyn flui_view::BuildContext,
    ) -> impl flui_view::IntoView {
        flui_widgets::SizedBox::square(10.0)
    }
}

impl flui_view::View for TornDown {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateful(self)
    }
}

/// The session's end tears the UI runtimes down before it returns while
/// their destructors can start within the budget; once the margin is spent
/// they are left for the system to end with the process (ADR-0260 §5).
///
/// Red-check: leave the teardown to the loop's exit, and the window's state drops only after the
/// loop stopped.
/// ```diff
/// src/app/runner/host.rs
/// -        super::owner_dispatch::end_session_teardown(tear_down);
/// +        super::owner_dispatch::end_session_teardown(false && tear_down);
/// ```
pub(crate) fn session_end_tears_down_only_with_time_left() {
    for (notice_delay, inline) in [(Duration::ZERO, true), (SPENT_MARGIN, false)] {
        let platform = flui_native::testing::HeadlessPlatform::new();
        let dropped = Rc::new(std::cell::Cell::new(None));
        let root = TornDown {
            turns: platform.owner_turns(),
            dropped: Rc::clone(&dropped),
            notice_delay,
        };
        let application =
            Application::new().config(AppConfig::new().exit_policy(ExitPolicy::OnLastWindowClosed));
        let run = HeadlessRun::start_on(application, root, platform);
        run.run_owner_turn();

        run.end_session(SessionEndPhase::Ending);
        assert_eq!(
            dropped.get(),
            Some(inline),
            "the window's state dropped while the loop ran only when the session end tore \
             it down itself (notice took {notice_delay:?})"
        );
        let report = run.join().expect("the session end returns Ok");
        assert_eq!(report.teardown, TEARDOWN_ORDER, "the loop's exit still ran");
        assert!(
            dropped.get().is_some(),
            "the window's state dropped by the exit"
        );
    }
}

/// A window root whose system-notice subscriber panics on the notices
/// `panics_on` picks, as application code that fails does.
#[derive(Clone)]
struct PanickingSubscriber {
    panics_on: fn(&flui_platform::HostNotice) -> bool,
}

struct PanickingSubscriberState {
    panics_on: fn(&flui_platform::HostNotice) -> bool,
    notices: Option<flui_view::HostNoticeSubscription>,
}

impl flui_view::StatefulView for PanickingSubscriber {
    type State = PanickingSubscriberState;

    fn create_state(&self, _ctx: &dyn flui_view::LifecycleContext) -> Self::State {
        PanickingSubscriberState {
            panics_on: self.panics_on,
            notices: None,
        }
    }
}

impl flui_view::ViewState<PanickingSubscriber> for PanickingSubscriberState {
    fn init_state(&mut self, ctx: &dyn flui_view::LifecycleContext) {
        let panics_on = self.panics_on;
        self.notices = Some(
            ctx.lifecycle_handle()
                .expect("a bound lifecycle")
                .subscribe_notices(move |notice| {
                    assert!(!panics_on(notice), "the notice subscriber fails");
                })
                .expect("the lifecycle is open"),
        );
    }

    fn build(
        &self,
        _view: &PanickingSubscriber,
        _ctx: &dyn flui_view::BuildContext,
    ) -> impl flui_view::IntoView {
        flui_widgets::SizedBox::square(10.0)
    }
}

impl flui_view::View for PanickingSubscriber {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateful(self)
    }
}

/// How a notice reaches the application in
/// [`a_notice_subscriber_panic_never_leaves_the_handler`].
#[derive(Clone, Copy, Debug)]
enum NoticeCase {
    /// `AppHandler::session_end` with the query.
    SessionQuery,
    /// `AppHandler::session_end` with the ending.
    SessionEnding,
    /// `AppHandler::host_notice`.
    HostNotice,
}

/// A system-notice subscriber that panics never unwinds out of the
/// application handler's method: the session end still gets its answer and
/// the run still returns (ADR-0258 §4, ADR-0260).
///
/// Characterization: the runtime's per-operation containment (ADR-0258 §1)
/// catches the subscriber before the handler's own catch does, so removing
/// either one alone keeps the row green.
pub(crate) fn a_notice_subscriber_panic_never_leaves_the_handler() {
    for case in [
        NoticeCase::SessionQuery,
        NoticeCase::SessionEnding,
        NoticeCase::HostNotice,
    ] {
        let panics_on: fn(&flui_platform::HostNotice) -> bool = match case {
            NoticeCase::SessionQuery => {
                |notice| matches!(notice, flui_platform::HostNotice::SessionEnding(_))
            }
            NoticeCase::SessionEnding => {
                |notice| matches!(notice, flui_platform::HostNotice::SessionEnded)
            }
            NoticeCase::HostNotice => |notice| matches!(notice, flui_platform::HostNotice::Sleep),
        };
        let root = PanickingSubscriber { panics_on };
        let application =
            Application::new().config(AppConfig::new().exit_policy(ExitPolicy::OnLastWindowClosed));
        let platform = flui_native::testing::HeadlessPlatform::new();
        let events = platform.host_events();
        let run = HeadlessRun::start_on(application, root, platform);
        run.run_owner_turn();

        let reached = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match case {
            NoticeCase::SessionQuery => {
                assert_eq!(
                    run.end_session(SessionEndPhase::Query),
                    SessionEndAnswer::Proceed,
                    "a panicking subscriber holds no block"
                );
                run.end_session(SessionEndPhase::Cancelled);
            }
            NoticeCase::SessionEnding => {
                assert_eq!(
                    run.end_session(SessionEndPhase::Ending),
                    SessionEndAnswer::Proceed
                );
            }
            NoticeCase::HostNotice => events.notice(flui_platform::SystemNotice::Sleep),
        }));
        assert!(
            reached.is_ok(),
            "{case:?}: the subscriber's panic left the handler"
        );
        run.run_owner_turn();
        let report = run.join().expect("the run returns");
        assert_eq!(report.exit, RunExit::Returned, "{case:?}");
    }
}

/// A note screen's state, which fails as the test asks when its window goes.
#[derive(Clone)]
struct FailingNote {
    /// The text `dispose` panics with.
    dispose_panic: Option<&'static str>,
    /// The text a capture of the state's lifecycle callback panics with when
    /// it is dropped.
    capture_panic: Option<&'static str>,
    /// How many of these states ran `dispose`.
    disposed: Rc<std::cell::Cell<u32>>,
}

struct FailingNoteState {
    note: FailingNote,
    subscription: Option<flui_view::LifecycleSubscription>,
}

impl flui_view::StatefulView for FailingNote {
    type State = FailingNoteState;

    fn create_state(&self, _ctx: &dyn flui_view::LifecycleContext) -> Self::State {
        FailingNoteState {
            note: self.clone(),
            subscription: None,
        }
    }
}

impl flui_view::ViewState<FailingNote> for FailingNoteState {
    fn init_state(&mut self, ctx: &dyn flui_view::LifecycleContext) {
        if let Some(text) = self.note.capture_panic {
            let capture = PanicsOnDrop(text);
            let (_, subscription) = ctx
                .lifecycle_handle()
                .expect("a bound lifecycle")
                .subscribe(move |_| {
                    let _held = &capture;
                })
                .expect("the lifecycle is open");
            self.subscription = Some(subscription);
        }
    }

    fn build(
        &self,
        _view: &FailingNote,
        _ctx: &dyn flui_view::BuildContext,
    ) -> impl flui_view::IntoView {
        flui_widgets::SizedBox::square(10.0)
    }

    fn dispose(&mut self) {
        self.note.disposed.set(self.note.disposed.get() + 1);
        if let Some(text) = self.note.dispose_panic {
            panic!("{text}");
        }
    }
}

impl flui_view::View for FailingNote {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateful(self)
    }
}

/// Runs `first` and `second` as the main window's content, closes that last window the
/// way the user does and joins the run.
fn close_the_last_window_of(
    first: FailingNote,
    second: FailingNote,
) -> flui_app::testing::ExitReport {
    let application =
        Application::new().config(AppConfig::new().exit_policy(ExitPolicy::OnLastWindowClosed));
    let run = HeadlessRun::start(application, flui_widgets::Column::new((first, second)));
    run.run_owner_turn();
    let windows = run.open_windows();
    assert_eq!(windows.len(), 1, "the main window is open");
    assert!(windows[0].simulate_close(), "the application lets it close");
    run.run_owner_turn();
    run.join().expect("a terminal panic is no run error")
}

/// R12: a `dispose` that panics as the last window closes on the real path
/// (the window's close, its presentation's close) disposes the other states
/// all the same, runs the whole exit and only then resumes the panic: 101
/// with the panic's text, no abort.
pub(crate) fn dispose_panic_on_last_window_close_resumes_after_flush() {
    let disposed = Rc::new(std::cell::Cell::new(0));
    let note = |dispose_panic| FailingNote {
        dispose_panic,
        capture_panic: None,
        disposed: Rc::clone(&disposed),
    };
    let report = close_the_last_window_of(note(Some("the note's dispose failed")), note(None));
    assert_eq!(
        report.exit,
        RunExit::Panicked {
            message: "the note's dispose failed".to_owned()
        }
    );
    assert_eq!(report.code(), flui_app::testing::EXIT_CODE_PANIC);
    assert_eq!(disposed.get(), 2, "the other state was disposed too");
    assert_eq!(
        report.teardown, TEARDOWN_ORDER,
        "every exit step ran before the panic resumed"
    );
}

/// R13: a callback capture whose `Drop` panics as the last window closes (the
/// window's lifecycle releases its observers before the tree is disposed)
/// is the exit's failure; what the tree still owns is not disposed, so a
/// later `dispose` that would panic never runs;
/// the services, the pools and the loop's return still follow.
pub(crate) fn capture_drop_panic_keeps_the_first_failure_and_still_flushes() {
    let disposed = Rc::new(std::cell::Cell::new(0));
    let report = close_the_last_window_of(
        FailingNote {
            dispose_panic: None,
            capture_panic: Some("the callback's capture failed to drop"),
            disposed: Rc::clone(&disposed),
        },
        FailingNote {
            dispose_panic: Some("a later dispose failed"),
            capture_panic: None,
            disposed: Rc::clone(&disposed),
        },
    );
    assert_eq!(
        report.exit,
        RunExit::Panicked {
            message: "the callback's capture failed to drop".to_owned()
        },
        "the first failure is the exit's"
    );
    assert_eq!(report.code(), flui_app::testing::EXIT_CODE_PANIC);
    assert_eq!(disposed.get(), 0, "the tree was not disposed");
    assert_eq!(
        report.teardown, TEARDOWN_ORDER,
        "the services, the pools and the loop's return followed the failure"
    );
}

/// The contained callback panics an application's frame-failure handler
/// was told of, by their text.
type CallbackPanics = std::sync::Arc<flui_foundation::sync::CrossThreadMutex<Vec<String>>>;

/// An application config whose frame-failure handler records each
/// `CallbackPanic` into `panics`.
fn reporting_callback_panics(panics: &CallbackPanics) -> AppConfig {
    let panics = std::sync::Arc::clone(panics);
    AppConfig::new()
        .exit_policy(ExitPolicy::OnLastWindowClosed)
        .frame_failure_handler(flui_app::FrameFailureHandlerFactory::new(move || {
            let panics = std::sync::Arc::clone(&panics);
            flui_app::FrameFailureHandler::new(move |report| {
                if let flui_app::FrameFailureKind::CallbackPanic { message, .. } = &report.kind {
                    panics.lock().push(message.to_string());
                }
            })
        }))
}

/// Presses and releases a finger at `at` in `window`, the application's turn
/// running after each.
fn tap(
    run: &flui_app::testing::HeadlessRunHandle,
    window: &flui_native::testing::HeadlessHostWindow,
    at: flui_foundation::geometry::Offset<f64>,
) {
    use flui_interaction::events::{PointerKind, make_down_event, make_up_event};
    for event in [
        make_down_event(at, PointerKind::Touch).expect("a finite position"),
        make_up_event(at, PointerKind::Touch).expect("a finite position"),
    ] {
        window.inject_event(flui_platform::PlatformInput::Pointer(event));
        run.run_owner_turn();
    }
}

/// R9: an application's tap handler that panics is contained at its own
/// boundary: one report with the panic's text, the window stays, and the
/// next tap reaches the handler.
pub(crate) fn a_panicking_tap_handler_reports_once_and_the_next_tap_works() {
    let panics = CallbackPanics::default();
    let taps = Rc::new(std::cell::Cell::new(0_u32));
    let counted = Rc::clone(&taps);
    let root = flui_widgets::GestureDetector::new()
        .behavior(flui_interaction::pointer::HitTestBehavior::Opaque)
        .on_tap(move |_| {
            counted.set(counted.get() + 1);
            assert!(counted.get() > 1, "the first tap's handler failed");
        })
        .child(flui_widgets::SizedBox::square(100.0));
    let application = Application::new().config(reporting_callback_panics(&panics));
    let run = HeadlessRun::start(application, root);
    run.run_owner_turn();
    let window = run
        .open_windows()
        .into_iter()
        .next()
        .expect("the main window");
    let at = flui_foundation::geometry::Offset::new(10.0, 10.0);

    tap(&run, &window, at);
    run.run_owner_turn();
    assert_eq!(taps.get(), 1, "the first tap reached the handler");
    assert_eq!(
        *panics.lock(),
        ["the first tap's handler failed"],
        "one report, with the panic's text"
    );

    tap(&run, &window, at);
    run.run_owner_turn();
    assert_eq!(taps.get(), 2, "the next tap reached the handler");
    assert_eq!(panics.lock().len(), 1, "no second report");
    assert!(run.is_running(), "the application still runs");
    run.join().expect("the run returns Ok");
}

/// A state that schedules a post-frame callback which panics, and keeps its
/// post-frame handle for the test.
#[derive(Clone)]
struct PostFramePanics {
    handle: Rc<RefCell<Option<flui_scheduler::PostFrameHandle>>>,
}

struct PostFramePanicsState {
    view: PostFramePanics,
}

impl flui_view::StatefulView for PostFramePanics {
    type State = PostFramePanicsState;

    fn create_state(&self, _ctx: &dyn flui_view::LifecycleContext) -> Self::State {
        PostFramePanicsState { view: self.clone() }
    }
}

impl flui_view::ViewState<PostFramePanics> for PostFramePanicsState {
    fn init_state(&mut self, ctx: &dyn flui_view::LifecycleContext) {
        let handle = ctx.post_frame_handle().expect("a frame scheduler");
        handle
            .schedule(|_| panic!("the post-frame callback failed"))
            .expect("the scheduler takes the callback");
        self.view.handle.replace(Some(handle));
    }

    fn build(
        &self,
        _view: &PostFramePanics,
        _ctx: &dyn flui_view::BuildContext,
    ) -> impl flui_view::IntoView {
        flui_widgets::SizedBox::square(10.0)
    }
}

impl flui_view::View for PostFramePanics {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateful(self)
    }
}

/// R9: a post-frame callback that panics is contained at its own boundary:
/// one report with the panic's text, and the next frame still runs the
/// callbacks scheduled for it.
pub(crate) fn a_panicking_post_frame_callback_reports_once_and_the_next_frame_builds() {
    let panics = CallbackPanics::default();
    let handle = Rc::new(RefCell::new(None));
    let view = PostFramePanics {
        handle: Rc::clone(&handle),
    };
    let application = Application::new().config(reporting_callback_panics(&panics));
    let run = HeadlessRun::start(application, view);
    run.run_owner_turn();
    assert_eq!(
        *panics.lock(),
        ["the post-frame callback failed"],
        "one report, with the panic's text"
    );

    let window = run
        .open_windows()
        .into_iter()
        .next()
        .expect("the main window");
    let ran = Rc::new(std::cell::Cell::new(false));
    let marked = Rc::clone(&ran);
    let handle = handle.borrow().clone().expect("init_state kept the handle");
    handle
        .schedule(move |_| marked.set(true))
        .expect("the scheduler still takes callbacks");
    // A post-frame callback asks for no frame; the one it runs after is asked for.
    handle
        .schedule_frame()
        .expect("the window's presentation is alive");
    flui_platform::PlatformWindow::request_redraw(&window);
    run.run_owner_turn();
    assert!(ran.get(), "the next frame ran its post-frame callback");
    assert_eq!(panics.lock().len(), 1, "no second report");
    run.join().expect("the run returns Ok");
}

/// Lets `drive` put a fault on the started `run`'s path, then closes the
/// last window as the user does and joins the run.
fn close_after(
    run: flui_app::testing::HeadlessRunHandle,
    drive: impl FnOnce(&flui_app::testing::HeadlessRunHandle, &flui_native::testing::HeadlessHostWindow),
) -> flui_app::testing::ExitReport {
    run.run_owner_turn();
    let window = run
        .open_windows()
        .into_iter()
        .next()
        .expect("the main window");
    drive(&run, &window);
    assert!(run.is_running(), "the fault ended the application early");
    assert!(window.simulate_close(), "the application lets it close");
    run.run_owner_turn();
    run.join().expect("the run returns")
}

/// A view whose `build` counts each call and panics.
#[derive(Clone)]
struct BuildFails {
    builds: Rc<std::cell::Cell<u32>>,
}

impl flui_view::StatelessView for BuildFails {
    fn build(&self, _ctx: &dyn flui_view::BuildContext) -> impl flui_view::IntoView {
        self.builds.set(self.builds.get() + 1);
        assert!(self.builds.get() == 0, "the build failed");
        flui_widgets::SizedBox::square(10.0)
    }
}

impl flui_view::View for BuildFails {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }
}

fn exit_code_of_an_ordinary_close() {
    let report = close_after(
        HeadlessRun::start(
            Application::new().config(AppConfig::new().exit_policy(ExitPolicy::OnLastWindowClosed)),
            flui_widgets::SizedBox::square(10.0),
        ),
        |_, _| {},
    );
    assert_eq!(report.code(), 0);
}

fn fail_the_tap() {
    panic!("the tap handler failed");
}

fn exit_code_after_a_tap_handler_panic() {
    let panics = CallbackPanics::default();
    let root = flui_widgets::GestureDetector::new()
        .behavior(flui_interaction::pointer::HitTestBehavior::Opaque)
        .on_tap(|_| fail_the_tap())
        .child(flui_widgets::SizedBox::square(100.0));
    let application = Application::new().config(reporting_callback_panics(&panics));
    let report = close_after(HeadlessRun::start(application, root), |run, window| {
        tap(
            run,
            window,
            flui_foundation::geometry::Offset::new(10.0, 10.0),
        );
    });
    assert_eq!(*panics.lock(), ["the tap handler failed"]);
    assert_eq!(report.code(), 0, "the contained panic left the exit alone");
}

fn exit_code_after_a_post_frame_panic() {
    let panics = CallbackPanics::default();
    let view = PostFramePanics {
        handle: Rc::default(),
    };
    let report = close_after(
        HeadlessRun::start(
            Application::new().config(reporting_callback_panics(&panics)),
            view,
        ),
        |_, _| {},
    );
    assert_eq!(*panics.lock(), ["the post-frame callback failed"]);
    assert_eq!(report.code(), 0, "the contained panic left the exit alone");
}

fn exit_code_after_a_build_panic() {
    let builds = Rc::new(std::cell::Cell::new(0));
    let view = BuildFails {
        builds: Rc::clone(&builds),
    };
    let report = close_after(
        HeadlessRun::start(
            Application::new().config(AppConfig::new().exit_policy(ExitPolicy::OnLastWindowClosed)),
            view,
        ),
        |_, _| {},
    );
    assert!(builds.get() > 0, "the failing build ran");
    assert_eq!(
        report.code(),
        0,
        "the substituted build left the exit alone"
    );
}

fn exit_code_after_a_close_handler_panic() {
    let panicked = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let handler = flui_app::CloseRequestHandler::new(move |_| {
        assert!(
            panicked.swap(true, std::sync::atomic::Ordering::SeqCst),
            "the close-request handler failed"
        );
        flui_app::CloseResponse::Close
    });
    let application = Application::new().config(
        AppConfig::new()
            .exit_policy(ExitPolicy::OnLastWindowClosed)
            .close_request_handler(handler),
    );
    let run = HeadlessRun::start(application, flui_widgets::SizedBox::square(10.0));
    let report = close_after(run, |run, window| {
        assert!(
            !window.simulate_close(),
            "the failed handler kept the window"
        );
        run.run_owner_turn();
    });
    assert_eq!(report.code(), 0, "the contained panic left the exit alone");
}

fn exit_code_after_a_dispose_panic_on_the_last_close() {
    let report = close_after(
        HeadlessRun::start(
            Application::new().config(AppConfig::new().exit_policy(ExitPolicy::OnLastWindowClosed)),
            FailingNote {
                dispose_panic: Some("the dispose failed"),
                capture_panic: None,
                disposed: Rc::default(),
            },
        ),
        |_, _| {},
    );
    assert_eq!(report.code(), flui_app::testing::EXIT_CODE_PANIC);
}

fn exit_code_after_a_destructor_panic_at_loop_exit() {
    let capture = PanicsOnDrop("the capture failed to drop");
    let application = Application::new()
        .config(AppConfig::new().exit_policy(ExitPolicy::OnLastWindowClosed))
        .on_ready(|handle, _| {
            drop(
                handle
                    .request_show_main_window()
                    .expect("the ready application shows its main window"),
            );
        });
    // The factory holds the capture; the exit drops the factory.
    let report = close_after(
        HeadlessRun::start_resident(application, move |_| {
            let _held = &capture;
            flui_widgets::SizedBox::square(10.0)
        }),
        |_, _| {},
    );
    assert_eq!(report.code(), flui_app::testing::EXIT_CODE_PANIC);
}

/// The exit code of each path of the user-panic table (ADR-0258 §3). A panic
/// in a handler, a post-frame callback, a `build` or a close-request handler
/// is contained, so the application later exits 0; one in a `dispose` or a
/// destructor on the way out exits 101 after the flush. No row expects an abort. A destructor that blocks
/// past the watchdog (124) runs in a child process: `runner_exit_codes`.
#[test]
fn user_panic_exit_code_matrix() {
    crate::run_table(
        "user_panic_exit_code_matrix",
        &[
            ("ordinary close", exit_code_of_an_ordinary_close),
            ("tap handler", exit_code_after_a_tap_handler_panic),
            ("post-frame callback", exit_code_after_a_post_frame_panic),
            ("build", exit_code_after_a_build_panic),
            (
                "close-request handler",
                exit_code_after_a_close_handler_panic,
            ),
            (
                "dispose on the last close",
                exit_code_after_a_dispose_panic_on_the_last_close,
            ),
            (
                "destructor at loop exit",
                exit_code_after_a_destructor_panic_at_loop_exit,
            ),
        ],
    );
}

/// The document the session-end rows store: one line of text.
#[derive(Debug, PartialEq)]
struct Note(String);

impl flui_view::persist::Document for Note {
    const NAME: flui_platform::StorageName = flui_platform::StorageName::from_static("notes");
    const VERSION: u32 = 1;

    fn initial() -> Self {
        Self(String::new())
    }

    fn encode(&self) -> Vec<u8> {
        self.0.clone().into_bytes()
    }

    fn decode(_version: u32, body: &[u8]) -> Result<Self, flui_view::persist::DecodeError> {
        String::from_utf8(body.to_vec())
            .map(Self)
            .map_err(|error| flui_view::persist::DecodeError::new(error.to_string()))
    }
}

/// What a [`NoteView`] hands its test: the document it opened, the
/// application code it ran and what to run from its next `build`.
#[derive(Default)]
struct NoteShared {
    notes: Option<flui_view::persist::Persisted<Note>>,
    rebuild: Option<flui_view::RebuildHandle>,
    /// Lifecycle states and host notices the window's observers were told.
    observed: usize,
    /// Run once from the next `build`, while the window's UI runtime is
    /// checked out to its frame.
    during_build: Option<Box<dyn FnOnce()>>,
    /// Taps the window's root received.
    taps: usize,
    /// Run once when the window's observer is told `Detached`.
    at_detached: Option<Box<dyn FnOnce()>>,
    lifecycle: Option<flui_view::LifecycleSubscription>,
    notices: Option<flui_view::HostNoticeSubscription>,
}

/// A window root that opens [`Note`] and counts what its observers are told.
#[derive(Clone)]
struct NoteView(Rc<RefCell<NoteShared>>);

struct NoteViewState(NoteView);

impl flui_view::StatefulView for NoteView {
    type State = NoteViewState;

    fn create_state(&self, _ctx: &dyn flui_view::LifecycleContext) -> Self::State {
        NoteViewState(self.clone())
    }
}

impl flui_view::ViewState<NoteView> for NoteViewState {
    fn init_state(&mut self, ctx: &dyn flui_view::LifecycleContext) {
        let lifecycle = ctx.lifecycle_handle().expect("a bound lifecycle");
        let counted = Rc::clone(&self.0.0);
        let (_, subscription) = lifecycle
            .subscribe(move |state| {
                let at_detached = {
                    let mut shared = counted.borrow_mut();
                    shared.observed += 1;
                    if state == flui_view::AppLifecycleState::Detached {
                        shared.at_detached.take()
                    } else {
                        None
                    }
                };
                if let Some(at_detached) = at_detached {
                    at_detached();
                }
            })
            .expect("the lifecycle is open");
        let counted = Rc::clone(&self.0.0);
        let notices = lifecycle
            .subscribe_notices(move |_| counted.borrow_mut().observed += 1)
            .expect("the lifecycle is open");
        let mut shared = self.0.0.borrow_mut();
        shared.notes = Some(flui_view::persist::Persisted::<Note>::open(ctx));
        shared.rebuild = Some(ctx.rebuild_handle());
        shared.lifecycle = Some(subscription);
        shared.notices = Some(notices);
    }

    fn build(
        &self,
        _view: &NoteView,
        _ctx: &dyn flui_view::BuildContext,
    ) -> impl flui_view::IntoView {
        let during = self.0.0.borrow_mut().during_build.take();
        if let Some(during) = during {
            during();
        }
        // Each tap repaints: the color tells an even count from an odd one.
        let color = if self.0.0.borrow().taps.is_multiple_of(2) {
            flui_painting::styling::Color::BLACK
        } else {
            flui_painting::styling::Color::WHITE
        };
        let counted = Rc::clone(&self.0.0);
        flui_widgets::GestureDetector::new()
            .behavior(flui_interaction::pointer::HitTestBehavior::Opaque)
            .on_tap(move |_| {
                let rebuild = {
                    let mut shared = counted.borrow_mut();
                    shared.taps += 1;
                    shared.rebuild.clone()
                };
                if let Some(rebuild) = rebuild {
                    rebuild.schedule(flui_view::RebuildReason::StateChange);
                }
            })
            .child(flui_widgets::ColoredBox::new(color).child(flui_widgets::SizedBox::square(10.0)))
    }
}

impl flui_view::View for NoteView {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateful(self)
    }
}

/// A run of one [`NoteView`] window whose IO runs only when the test drives
/// `pools`, storing under `root`, with [`Note`] loaded.
struct NoteRun {
    run: flui_app::testing::HeadlessRunHandle,
    events: flui_native::testing::HeadlessHostEvents,
    shared: Rc<RefCell<NoteShared>>,
    pools: flui_runtime::execution::DeterministicExecutors,
    root: tempfile::TempDir,
}

impl NoteRun {
    fn start() -> Self {
        Self::start_on(|platform| platform)
    }

    /// [`Self::start`] on the headless platform `configure` makes.
    fn start_on(
        configure: impl FnOnce(
            flui_native::testing::HeadlessPlatform,
        ) -> flui_native::testing::HeadlessPlatform,
    ) -> Self {
        let root = tempfile::tempdir().expect("a temporary data root");
        let pools = flui_runtime::execution::DeterministicExecutors::new();
        let shared = Rc::new(RefCell::new(NoteShared::default()));
        let view = NoteView(Rc::clone(&shared));
        let application = Application::new().config(
            AppConfig::new()
                .executors(pools.host_executors())
                .storage_dir(
                    flui_platform::AppDataDir::try_new("session-end")
                        .expect("a plain name is a valid directory"),
                )
                .exit_policy(ExitPolicy::OnLastWindowClosed),
        );
        let platform =
            configure(flui_native::testing::HeadlessPlatform::new().with_data_root(root.path()));
        let events = platform.host_events();
        let run = HeadlessRun::start_on(application, view, platform);
        run.run_owner_turn();
        let notes = shared
            .borrow()
            .notes
            .clone()
            .expect("the window is mounted");
        let mut load = std::pin::pin!(notes.load());
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        let loaded = (0..100).find_map(|_| {
            pools.run_until_idle();
            run.run_owner_turn();
            match std::future::Future::poll(load.as_mut(), &mut context) {
                std::task::Poll::Ready(loaded) => Some(loaded),
                std::task::Poll::Pending => None,
            }
        });
        loaded
            .expect("the load finishes once its read runs")
            .expect("an absent file loads the initial value");
        Self {
            run,
            events,
            shared,
            pools,
            root,
        }
    }

    fn notes(&self) -> flui_view::persist::Persisted<Note> {
        self.shared.borrow().notes.clone().expect("mounted")
    }

    /// The stored bytes of [`Note`], if its file is on disk.
    /// Whether the stored file holds `text` as its body.
    fn stores(&self, text: &str) -> bool {
        holds(walk_for_notes(self.root.path()), text)
    }

    /// Run the IO pool on another thread from `after` on, as a pool whose
    /// threads are busy until then, until the returned driver is dropped.
    fn drive_io_after(&self, after: Duration) -> IoDriver {
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let pools = self.pools.clone();
        let stopped = std::sync::Arc::clone(&stop);
        let thread = std::thread::spawn(move || {
            std::thread::sleep(after);
            while !stopped.load(std::sync::atomic::Ordering::Acquire) {
                pools.run_until_idle();
                std::thread::sleep(Duration::from_millis(1));
            }
        });
        IoDriver {
            stop,
            thread: Some(thread),
        }
    }
}

/// Drives the IO pool on its own thread until dropped.
struct IoDriver {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for IoDriver {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// How long the IO pool stays busy in the session-end rows: long enough that
/// a session end that does not wait for the write returns first.
const IO_BUSY: Duration = Duration::from_millis(200);

/// The `Ending` phase writes what the documents published before it
/// returns, waiting for a write already in flight, and the framework's share
/// stays within `SESSION_END_BUDGET` (ADR-0260), even when the write never
/// finishes.
///
/// Red-check: skip the flush in the `Ending` phase, and the phase returns before the busy pool
/// writes.
/// ```diff
/// /crates/flui-runtime/src/owner_turn/session_end.rs
/// -    let unfinished = caught.contain(|| host.flush(deadline)).flatten();
/// +    let unfinished = caught.contain(|| None).flatten();
/// ```
pub(crate) fn session_end_flushes_the_registry_within_the_framework_budget() {
    let note = NoteRun::start();
    note.notes()
        .set(Note("written at the session end".to_owned()))
        .expect("the loaded document takes the value");
    note.run.run_owner_turn();
    let driver = note.drive_io_after(IO_BUSY);
    assert_eq!(
        note.run.end_session(SessionEndPhase::Query),
        SessionEndAnswer::Proceed
    );
    let started = Instant::now();
    note.run.end_session(SessionEndPhase::Ending);
    let took = started.elapsed();
    assert!(
        note.stores("written at the session end"),
        "the Ending phase returned with the published bytes on disk"
    );
    assert!(
        took < flui_testing::host::SESSION_END_BUDGET,
        "the flush took {took:?}"
    );
    note.run.run_owner_turn();
    note.run.join().expect("the run returns Ok");
    drop(driver);

    // A pool that never runs the write costs the session end no more than
    // its budget: the write is left to the pool, reported unfinished.
    let note = NoteRun::start();
    note.notes()
        .set(Note("never written".to_owned()))
        .expect("the loaded document takes the value");
    note.run.run_owner_turn();
    let started = Instant::now();
    note.run.end_session(SessionEndPhase::Ending);
    let took = started.elapsed();
    assert!(!note.stores("never written"));
    assert!(
        took < flui_testing::host::SESSION_END_BUDGET + Duration::from_secs(1),
        "a stuck write held the session end for {took:?}"
    );
}

/// A phone's background, as the headless platform stands in for one.
fn phone(
    window: Duration,
) -> impl FnOnce(flui_native::testing::HeadlessPlatform) -> flui_native::testing::HeadlessPlatform {
    move |platform| {
        platform.with_session_end_support(flui_platform::SessionEndSupport::Background { window })
    }
}

/// Run owner turns until the platform was released `releases` times, for at
/// most `within`.
fn turn_until_released(note: &NoteRun, releases: usize, within: Duration) -> bool {
    let until = Instant::now() + within;
    while Instant::now() < until {
        note.run.run_owner_turn();
        if note.events.session_end_releases() >= releases {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

/// On a phone, a value the session end's inline flush could not store (a
/// write still in flight, or one that failed) holds the process in the
/// background (`Block`) and the application stays up; the background writes
/// a failed value again, and the platform is released once every value is
/// stored, or once the platform's window passes with the value reported
/// unstored. A flush that finished inline holds nothing.
///
/// Red-check: answer `Proceed` whatever is in flight, and the held rows see no `Block`.
/// ```diff
/// /crates/flui-runtime/src/owner_turn/session_end.rs
/// -            host.hold_background(writes, clock.now() + window)
/// +            let _ = (writes, window);
/// +            SessionEndAnswer::Proceed
/// ```
pub(crate) fn a_phone_holds_its_background_until_what_is_unstored_is_stored() {
    // Stored inline: nothing to hold.
    let note = NoteRun::start_on(phone(Duration::from_secs(4)));
    note.notes()
        .set(Note("stored inline".to_owned()))
        .expect("the loaded document takes the value");
    note.run.run_owner_turn();
    let driver = note.drive_io_after(Duration::ZERO);
    assert_eq!(
        note.run.end_session(SessionEndPhase::Ending),
        SessionEndAnswer::Proceed
    );
    assert!(note.stores("stored inline"));
    note.run.run_owner_turn();
    assert_eq!(note.events.session_end_releases(), 0, "nothing was held");
    assert!(note.run.is_running(), "the application stays up");
    note.run.join().expect("the run returns Ok");
    drop(driver);

    // Stored after the inline flush gave up: held, then released.
    let note = NoteRun::start_on(phone(Duration::from_secs(4)));
    note.notes()
        .set(Note("stored in the background".to_owned()))
        .expect("the loaded document takes the value");
    note.run.run_owner_turn();
    let driver =
        note.drive_io_after(flui_testing::host::SESSION_END_BUDGET + Duration::from_millis(300));
    assert_eq!(
        note.run.end_session(SessionEndPhase::Ending),
        SessionEndAnswer::Block,
        "the write in flight holds the background"
    );
    assert!(!note.stores("stored in the background"));
    note.run.run_owner_turn();
    assert_eq!(
        note.events.session_end_releases(),
        0,
        "held while the write runs"
    );
    assert!(
        turn_until_released(&note, 1, Duration::from_secs(3)),
        "the stored write released the platform"
    );
    assert!(note.stores("stored in the background"));
    assert!(note.run.is_running(), "the application stays up");
    note.run.join().expect("the run returns Ok");
    drop(driver);

    // A write that failed, and failed again in the inline flush, is written
    // again in the background once its storage takes it: held, then
    // released stored.
    let note = NoteRun::start_on(phone(Duration::from_secs(4)));
    let driver = note.drive_io_after(Duration::ZERO);
    note.notes()
        .set(Note("stored first".to_owned()))
        .expect("the loaded document takes the value");
    note.run.run_owner_turn();
    let until = Instant::now() + Duration::from_secs(3);
    while !note.stores("stored first") {
        assert!(Instant::now() < until, "the first value is stored");
        note.run.run_owner_turn();
        std::thread::sleep(Duration::from_millis(5));
    }
    // A directory where the store's lock file stands refuses every write
    // the store compares first, and leaves the stored value as it was.
    let file = notes_path(note.root.path()).expect("the stored value's file");
    let lock = file.with_file_name(".flui-storage.lock");
    std::fs::remove_file(&lock).expect("the store's lock file goes");
    std::fs::create_dir_all(lock.join("in the way")).expect("a directory takes its place");
    note.notes()
        .set(Note("stored in the background after failing".to_owned()))
        .expect("the loaded document takes the value");
    note.run.run_owner_turn();
    assert_eq!(
        note.run.end_session(SessionEndPhase::Ending),
        SessionEndAnswer::Block,
        "the failed write holds the background"
    );
    std::fs::remove_dir_all(&lock).expect("the directory goes");
    assert!(
        turn_until_released(&note, 1, Duration::from_secs(3)),
        "the write stored in the background released the platform"
    );
    assert!(note.stores("stored in the background after failing"));
    note.run.join().expect("the run returns Ok");
    drop(driver);

    // Never stored: released when the window passes.
    let window = Duration::from_millis(300);
    let note = NoteRun::start_on(phone(window));
    note.notes()
        .set(Note("never stored".to_owned()))
        .expect("the loaded document takes the value");
    note.run.run_owner_turn();
    assert_eq!(
        note.run.end_session(SessionEndPhase::Ending),
        SessionEndAnswer::Block
    );
    let ended = Instant::now();
    assert!(
        turn_until_released(&note, 1, window + Duration::from_secs(2)),
        "the window's end released the platform"
    );
    assert!(
        ended.elapsed() >= window.saturating_sub(Duration::from_millis(50)),
        "released only once the window passed"
    );
    assert!(!note.stores("never stored"));
    note.run.join().expect("the run returns Ok");
}

/// A session end reported while the window's UI runtime is checked out
/// to its frame still writes the published bytes, and runs none of the
/// window's observers while the runtime is out (ADR-0260 §3).
///
/// Red-check: skip the flush while a runtime is checked out, and the bytes are not on disk when
/// the phase returns.
/// ```diff
/// /crates/flui-runtime/src/owner_turn/session_end.rs
/// -    let unfinished = caught.contain(|| host.flush(deadline)).flatten();
/// +    let unfinished = (!host.is_runtime_busy())
/// +        .then(|| caught.contain(|| host.flush(deadline)).flatten())
/// +        .flatten();
/// ```
pub(crate) fn session_end_with_a_checked_out_runtime_writes_registry_bytes_and_calls_no_user_code()
{
    let note = NoteRun::start();
    note.notes()
        .set(Note("written while checked out".to_owned()))
        .expect("the loaded document takes the value");
    note.run.run_owner_turn();
    let observed_before = note.shared.borrow().observed;
    let driver = note.drive_io_after(IO_BUSY);
    let inside = Rc::new(RefCell::new(None));
    let (answered, events, root) = (
        Rc::clone(&inside),
        note.events.clone(),
        note.root.path().to_owned(),
    );
    let shared = Rc::downgrade(&note.shared);
    note.shared.borrow_mut().during_build = Some(Box::new(move || {
        events.session_end(SessionEndPhase::Query);
        events.session_end(SessionEndPhase::Ending);
        let observed = shared
            .upgrade()
            .and_then(|shared| shared.try_borrow().ok().map(|shared| shared.observed));
        let stored = walk_for_notes(&root);
        answered.replace(Some((observed, stored)));
    }));
    let rebuild = note.shared.borrow().rebuild.clone().expect("mounted");
    rebuild.schedule(flui_view::RebuildReason::StateChange);
    note.run.run_owner_turn();
    let (observed, stored) = inside.take().expect("the build ran");
    assert_eq!(
        observed,
        Some(observed_before),
        "no observer ran while the runtime was checked out"
    );
    assert!(
        holds(stored, "written while checked out"),
        "the bytes were on disk when the Ending phase returned"
    );
    note.run.run_owner_turn();
    note.run.join().expect("the run returns Ok");
    drop(driver);
}

/// The stored bytes of [`Note`] under `root`, if its file is there.
fn walk_for_notes(root: &std::path::Path) -> Option<Vec<u8>> {
    std::fs::read_dir(root).ok()?.find_map(|entry| {
        let path = entry.ok()?.path();
        if path.is_dir() {
            walk_for_notes(&path)
        } else if path.file_name()? == "notes" {
            std::fs::read(path).ok()
        } else {
            None
        }
    })
}

/// Where the stored file of [`Note`] is, under `root`.
fn notes_path(root: &std::path::Path) -> Option<std::path::PathBuf> {
    std::fs::read_dir(root).ok()?.find_map(|entry| {
        let path = entry.ok()?.path();
        if path.is_dir() {
            notes_path(&path)
        } else if path.file_name()? == "notes" {
            Some(path)
        } else {
            None
        }
    })
}

/// Whether `stored` holds `text` as the body after its header line.
fn holds(stored: Option<Vec<u8>>, text: &str) -> bool {
    stored.is_some_and(|bytes| bytes.ends_with(format!("\n{text}").as_bytes()))
}

/// A session end that comes while a document writes an older value stores
/// the latest one: the flush waits for the write in flight, then writes the
/// bytes published after it (ADR-0259 §5).
///
/// Red-check: let the flush give up on a write in flight instead of waiting for it, and the latest
/// value is not on disk.
/// ```diff
/// /crates/flui-view/src/flush_registry.rs
/// -                if self.write_ended.wait_until(&mut slots, deadline) == WaitEnd::TimedOut {
/// +                if true {
/// ```
pub(crate) fn session_end_during_a_write_writes_the_latest_registry_bytes() {
    let note = NoteRun::start();
    let notes = note.notes();
    notes
        .set(Note("older".to_owned()))
        .expect("the loaded document takes the value");
    note.run.run_owner_turn();
    notes
        .set(Note("latest".to_owned()))
        .expect("the document takes a later value while the first writes");
    note.run.run_owner_turn();
    let driver = note.drive_io_after(IO_BUSY);
    note.run.end_session(SessionEndPhase::Query);
    note.run.end_session(SessionEndPhase::Ending);
    assert!(note.stores("latest"), "the latest value is on disk");
    note.run.run_owner_turn();
    note.run.join().expect("the run returns Ok");
    drop(driver);
}

/// A write in flight does not hold up a session end: the query proceeds,
/// since the flush writes the published bytes; only a failed write, which
/// waits for the user's decision, refuses it (ADR-0259 §2).
///
/// Red-check: let the document's write hold refuse a session end, and the query answers `Block`.
/// ```diff
/// /crates/flui-view/src/persist/persisted.rs
/// -                SaveStatus::Saving => Some(HoldKind::Work),
/// +                SaveStatus::Saving => Some(HoldKind::Decision),
/// ```
pub(crate) fn session_end_never_blocks_for_work_in_progress() {
    let note = NoteRun::start();
    note.notes()
        .set(Note("in progress".to_owned()))
        .expect("the loaded document takes the value");
    note.run.run_owner_turn();
    assert_eq!(
        note.notes().status(),
        flui_view::persist::SaveStatus::Saving
    );
    assert_eq!(
        note.run.end_session(SessionEndPhase::Query),
        SessionEndAnswer::Proceed,
        "a write in flight lets the session end"
    );
    note.run.end_session(SessionEndPhase::Cancelled);
    let driver = note.drive_io_after(Duration::ZERO);
    note.run.join().expect("the run returns Ok");
    drop(driver);
}

/// A write the exit's flush cannot finish by its deadline costs the exit no
/// more than its budget and leaves the file whole: the run returns `Ok` with
/// code 0, and the file holds the value stored before, never part of the
/// later one (ADR-0258 §7). The later value is published by a `Detached`
/// observer, after the close was accepted, so no hold kept the window open.
///
/// Red-check: let the exit's flush wait for a write in flight well past its deadline, and the exit
/// outlasts its budget.
/// ```diff
/// /crates/flui-view/src/flush_registry.rs
/// -                if self.write_ended.wait_until(&mut slots, deadline) == WaitEnd::TimedOut {
/// +                let late = deadline + std::time::Duration::from_secs(10);
/// +                if self.write_ended.wait_until(&mut slots, late) == WaitEnd::TimedOut {
/// ```
pub(crate) fn a_write_past_the_deadline_leaves_a_whole_file_and_exits_ok() {
    let note = NoteRun::start();
    let notes = note.notes();
    notes
        .set(Note("stored before the close".to_owned()))
        .expect("the loaded document takes the value");
    for _ in 0..100 {
        if notes.status() == flui_view::persist::SaveStatus::Clean {
            break;
        }
        note.pools.run_until_idle();
        note.run.run_owner_turn();
    }
    assert_eq!(notes.status(), flui_view::persist::SaveStatus::Clean);
    assert!(note.stores("stored before the close"));

    note.shared.borrow_mut().at_detached = Some(Box::new(move || {
        notes
            .set(Note("published at Detached".to_owned()))
            .expect("the document takes a value at Detached");
    }));
    let window = note
        .run
        .open_windows()
        .into_iter()
        .next()
        .expect("the main window");
    assert!(window.simulate_close(), "nothing holds the close");
    note.run.run_owner_turn();
    // The IO pool never runs again: the later write stays in flight.
    let started = Instant::now();
    let report = note
        .run
        .join()
        .expect("a flush past its deadline is no run error");
    let took = started.elapsed();
    assert_eq!(report.exit, RunExit::Returned);
    assert_eq!(report.code(), 0);
    assert!(
        took < Duration::from_secs(7),
        "the exit took {took:?}, past the six-second budget"
    );
    assert!(
        holds(walk_for_notes(note.root.path()), "stored before the close"),
        "the file holds the earlier value whole"
    );
}

/// A write the store has not finished keeps the window live: it presents
/// frames and its taps reach the application while the document is
/// `Saving`, and the write lands once the store runs.
///
/// A write made on the owner thread, blocking until the IO pool runs, would never let the first
/// owner turn after `set` return.
pub(crate) fn a_blocked_store_keeps_frames_and_input_live() {
    let note = NoteRun::start();
    let notes = note.notes();
    let window = note
        .run
        .open_windows()
        .into_iter()
        .next()
        .expect("the main window");
    let renderer = note.run.renderer(&window).expect("the window renders");
    notes
        .set(Note("held by the store".to_owned()))
        .expect("the loaded document takes the value");
    note.run.run_owner_turn();
    // Nothing drives the IO pool: the store holds the write.
    assert_eq!(notes.status(), flui_view::persist::SaveStatus::Saving);
    assert!(!note.stores("held by the store"), "the write is held");

    let presented = renderer.frames_presented();
    tap(
        &note.run,
        &window,
        flui_foundation::geometry::Offset::new(5.0, 5.0),
    );
    assert_eq!(
        note.shared.borrow().taps,
        1,
        "the tap reached the application"
    );
    flui_platform::PlatformWindow::request_redraw(&window);
    note.run.run_owner_turn();
    assert!(
        renderer.frames_presented() > presented,
        "the tap's repaint is presented while the write is held"
    );
    assert_eq!(
        notes.status(),
        flui_view::persist::SaveStatus::Saving,
        "and the write is still held"
    );

    for _ in 0..100 {
        if notes.status() == flui_view::persist::SaveStatus::Clean {
            break;
        }
        note.pools.run_until_idle();
        note.run.run_owner_turn();
    }
    assert!(
        note.stores("held by the store"),
        "the write lands once the store runs"
    );
    assert!(window.simulate_close(), "nothing holds the close");
    note.run.run_owner_turn();
    let report = note.run.join().expect("the run returns Ok");
    assert_eq!(report.code(), 0);
}

// Each of these waits a real exit or session-end budget (2 to 12 s), so it stands alone to run beside the table.

#[test]
fn a_hung_service_and_compute_job_end_within_the_exit_budget_alone() {
    crate::run_table(
        "a_hung_service_and_compute_job_end_within_the_exit_budget",
        &[(
            "a_hung_service_and_compute_job_end_within_the_exit_budget",
            a_hung_service_and_compute_job_end_within_the_exit_budget,
        )],
    );
}

#[test]
fn session_end_skips_detached_once_the_notice_spent_the_margin_alone() {
    crate::run_table(
        "session_end_skips_detached_once_the_notice_spent_the_margin",
        &[(
            "session_end_skips_detached_once_the_notice_spent_the_margin",
            session_end_skips_detached_once_the_notice_spent_the_margin,
        )],
    );
}

#[test]
fn a_slow_observer_stops_the_session_end_delivery_alone() {
    crate::run_table(
        "a_slow_observer_stops_the_session_end_delivery",
        &[(
            "a_slow_observer_stops_the_session_end_delivery",
            a_slow_observer_stops_the_session_end_delivery,
        )],
    );
}

#[test]
fn session_end_tears_down_only_with_time_left_alone() {
    crate::run_table(
        "session_end_tears_down_only_with_time_left",
        &[(
            "session_end_tears_down_only_with_time_left",
            session_end_tears_down_only_with_time_left,
        )],
    );
}

#[test]
fn session_end_flushes_the_registry_within_the_framework_budget_alone() {
    crate::run_table(
        "session_end_flushes_the_registry_within_the_framework_budget",
        &[(
            "session_end_flushes_the_registry_within_the_framework_budget",
            session_end_flushes_the_registry_within_the_framework_budget,
        )],
    );
}

#[test]
fn a_phone_holds_its_background_until_what_is_unstored_is_stored_alone() {
    crate::run_table(
        "a_phone_holds_its_background_until_what_is_unstored_is_stored",
        &[(
            "a_phone_holds_its_background_until_what_is_unstored_is_stored",
            a_phone_holds_its_background_until_what_is_unstored_is_stored,
        )],
    );
}

#[test]
fn a_write_past_the_deadline_leaves_a_whole_file_and_exits_ok_alone() {
    crate::run_table(
        "a_write_past_the_deadline_leaves_a_whole_file_and_exits_ok",
        &[(
            "a_write_past_the_deadline_leaves_a_whole_file_and_exits_ok",
            a_write_past_the_deadline_leaves_a_whole_file_and_exits_ok,
        )],
    );
}
