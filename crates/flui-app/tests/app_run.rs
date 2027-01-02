//! A whole application driven through a [`Tester`] over its connection
//! ([`AppRun`]): its start, a timer and an animation on the run's virtual clock, a second window
//! with a tester of its own, a window the user closes and an application that quits or panics
//! under the test.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use flui_app::testing::AppRun;
use flui_app::{AppConfig, AppHandle, Application, ExitPolicy};
use flui_native::testing::HeadlessPlatform;
use flui_painting::TextSizingKind;
use flui_platform::{Launch, OpenTarget, OpenedFile, OpenedItems};
use flui_protocol::client::{Connection as _, FRAME, VirtualClock as _};
use flui_protocol::report::{Outcome, UnpassedCheck};
use flui_protocol::tree::WindowId;
use flui_protocol::wait::Condition;
use flui_runtime::frame_failure::{FrameFailureHandler, FrameFailureHandlerFactory};
use flui_scheduler::{AsyncDriver, TaskToken, TimerHandle};
use flui_testing::scenario::{Tester, find, matcher};
use flui_view::environment::MediaQuery;
use flui_view::{
    BuildContext, IntoView, LifecycleContext, NewWindow, OpenWindow, RebuildHandle, RebuildReason,
    StatefulView, StatelessView, ViewExt as _, ViewState, Windows,
};
use flui_widgets::{AnimatedOpacity, AnimatedSize, Center, Column, RawButton, Text};

/// How long the timer of the button "Later" takes: far longer than a test may.
const LATER: Duration = Duration::from_secs(4);

/// What the application under test shows and holds.
#[derive(Clone, Default)]
struct Shared {
    status: Rc<RefCell<String>>,
    shown: Rc<Cell<bool>>,
    opened: Rc<RefCell<Option<OpenWindow>>>,
    app: Rc<RefCell<Option<AppHandle>>>,
    /// Whether the state panics as it is disposed of.
    breaks: Rc<Cell<bool>>,
    /// The same of the second window's state.
    settings_break: Rc<Cell<bool>>,
}

/// The view of the second window.
#[derive(Clone, StatefulView)]
struct Settings {
    dark: Rc<dyn Fn(&str)>,
    breaks: Rc<Cell<bool>>,
}

struct SettingsState(Rc<Cell<bool>>);

impl StatefulView for Settings {
    type State = SettingsState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> SettingsState {
        SettingsState(Rc::clone(&self.breaks))
    }
}

impl ViewState<Settings> for SettingsState {
    fn dispose(&mut self) {
        assert!(!self.0.get(), "the settings broke");
    }

    fn build(&self, view: &Settings, _ctx: &dyn BuildContext) -> impl IntoView {
        let dark = Rc::clone(&view.dark);
        RawButton::new(Text::new("Dark mode")).on_pressed(move |_| dark("Dark"))
    }
}

#[derive(Clone, StatefulView)]
struct Home(Shared);

struct HomeState {
    shared: Shared,
    rebuild: RebuildHandle,
    windows: Windows,
    driver: AsyncDriver,
    timer: TimerHandle,
    later: Rc<RefCell<Option<TaskToken>>>,
}

impl StatefulView for Home {
    type State = HomeState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> HomeState {
        HomeState {
            shared: self.0.clone(),
            rebuild: ctx.rebuild_handle(),
            windows: ctx.windows().expect("the runner opens windows"),
            driver: ctx.async_driver().expect("the runtime runs tasks"),
            timer: ctx.timer().expect("the runtime keeps time"),
            later: Rc::default(),
        }
    }
}

impl ViewState<Home> for HomeState {
    fn dispose(&mut self) {
        assert!(!self.shared.breaks.get(), "the state broke");
    }

    fn build(&self, _view: &Home, _ctx: &dyn BuildContext) -> impl IntoView {
        let say = {
            let (shared, rebuild) = (self.shared.clone(), self.rebuild.clone());
            Rc::new(move |status: &str| {
                shared.status.replace(status.to_owned());
                rebuild.schedule(RebuildReason::StateChange);
            })
        };
        let button = |label: &str, press: Box<dyn Fn()>| {
            RawButton::new(Text::new(label.to_owned()))
                .on_pressed(move |_| press())
                .boxed()
        };
        let later = {
            let (say, timer) = (Rc::clone(&say), self.timer.clone());
            let (driver, slot) = (self.driver.clone(), Rc::clone(&self.later));
            Box::new(move || {
                let (say, timer) = (Rc::clone(&say), timer.clone());
                let token = driver.spawn_local(Box::pin(async move {
                    timer.sleep(LATER).await;
                    say("Rang");
                }));
                slot.replace(Some(token));
            })
        };
        let fade = {
            let (shown, rebuild) = (Rc::clone(&self.shared.shown), self.rebuild.clone());
            Box::new(move || {
                shown.set(!shown.get());
                rebuild.schedule(RebuildReason::StateChange);
            })
        };
        let open = {
            let (windows, opened) = (self.windows.clone(), Rc::clone(&self.shared.opened));
            let breaks = Rc::clone(&self.shared.settings_break);
            Box::new(move || {
                let window = windows
                    .open(
                        NewWindow::new().title("Settings"),
                        Settings {
                            dark: Rc::clone(&say) as Rc<dyn Fn(&str)>,
                            breaks: Rc::clone(&breaks),
                        },
                    )
                    .expect("the runner admits the open");
                opened.replace(Some(window));
            })
        };
        let quit = {
            let app = Rc::clone(&self.shared.app);
            Box::new(move || {
                let app = app.borrow();
                let app = app.as_ref().expect("the application is up");
                app.request_quit().expect("the loop takes the quit");
            })
        };
        Column::new(vec![
            Text::new(format!("Status: {}", self.shared.status.borrow())).boxed(),
            AnimatedOpacity::new(if self.shared.shown.get() { 1.0 } else { 0.0 })
                .child(Text::new("Faded in"))
                .boxed(),
            button("Later", later),
            button("Fade", fade),
            button("Settings", open),
            button("Quit", quit),
            button("Break", Box::new(|| panic!("the button broke"))),
        ])
    }
}

/// The application, run from its start, and what it holds.
fn start() -> (AppRun, Shared) {
    let shared = Shared::default();
    let app = Rc::clone(&shared.app);
    let application = Application::new()
        .config(AppConfig::new().exit_policy(ExitPolicy::OnLastWindowClosed))
        .on_ready(move |handle, _| {
            app.replace(Some(handle.clone()));
        });
    (AppRun::start(application, Home(shared.clone())), shared)
}

/// The reasons of the checks named `name` that failed.
fn failed(unpassed: &[UnpassedCheck], name: &str) -> Vec<String> {
    unpassed
        .iter()
        .map(UnpassedCheck::check)
        .filter(|check| check.name == name)
        .filter_map(|check| match &check.outcome {
            Outcome::Failed { reason } => Some(reason.clone()),
            _ => None,
        })
        .collect()
}

/// A wait of five seconds, one that is met and one that runs out while work is live, costs the
/// frames it runs and no second of the test's own time; a wait on an already-idle app ends at
/// once with `WaitEnd::Idle` instead of burning its timeout (`HostHalf::Complete`).
#[test]
fn app_run_waits_in_virtual_time() {
    let (run, _shared) = start();
    let mut t = Tester::attach_any(run);
    t.tap(&find::button("Later"));
    let before = t.connection_mut().now().time;
    let from = Instant::now();
    t.expect(&find::text("Status: Rang"), matcher::exists());
    let rang = t.connection_mut().now().time.saturating_sub(before);
    assert!(
        rang.abs_diff(LATER) < Duration::from_millis(500),
        "the timer rang when it was due: {rang:?}"
    );
    // With HostHalf::Complete the now-idle app ends an impossible wait immediately instead of
    // burning five virtual seconds.
    let idle_before = t.connection_mut().now().time;
    t.try_expect(&find::text("Status: Never"), matcher::exists())
        .expect_err("nothing says so");
    let idle_waited = t.connection_mut().now().time.saturating_sub(idle_before);
    assert!(
        idle_waited < Duration::from_millis(200),
        "idle app ends wait immediately: {idle_waited:?}"
    );

    // While a timer is still live, the wait advances virtual time until it ends.
    t.tap(&find::button("Later"));
    t.try_expect(&find::text("Status: Never"), matcher::exists())
        .expect_err("still nothing says so");
    let waited = t.connection_mut().now().time.saturating_sub(before);
    let took = from.elapsed();
    assert!(
        waited >= Duration::from_secs(8),
        "both live waits held out in virtual time: {waited:?}"
    );
    assert!(took < LATER, "they took {took:?} of the test");
    t.finish();
}

/// A frame of the run is one refresh of its screen: an animation has one at each, and an
/// application at rest none.
#[test]
fn an_animation_has_a_frame_at_each_refresh() {
    let (run, _shared) = start();
    let mut t = Tester::attach_any(run);
    let frames = |t: &mut Tester<AppRun>| t.connection_mut().now().frame.expect("it is open");
    let _ = t.settle();
    let rest = frames(&mut t);
    t.pump_for(FRAME * 20);
    assert_eq!(frames(&mut t), rest, "nothing changed");

    t.tap(&find::button("Fade"));
    let started = frames(&mut t);
    for shown in 1..=5 {
        t.pump();
        assert_eq!(frames(&mut t), started + shown, "one frame a refresh");
    }
    let _ = t.settle();
    let done = frames(&mut t);
    assert!(
        done < started + 40,
        "a fade ends: {} frames",
        done - started
    );
    t.pump_for(FRAME * 20);
    assert_eq!(frames(&mut t), done, "and the application rests again");
    t.finish();
}

/// A window the application opens has a tester of its own beside the first one's, and what is
/// done in one shows in the other.
#[test]
fn a_window_opened_later_has_a_tester_of_its_own() {
    let (run, _shared) = start();
    let mut main = Tester::attach_any(run);
    main.tap(&find::button("Settings"));
    let opened = main
        .connection_mut()
        .next_window()
        .expect("the button opened a window");
    let mut settings = Tester::attach_any(opened);
    settings.tap(&find::button("Dark mode"));
    main.expect(&find::text("Status: Dark"), matcher::exists());

    settings.finish();
    main.tap(&find::button("Later"));
    main.expect(&find::text("Status: Rang"), matcher::exists());
    main.finish();
}

/// The wait for a window nothing opens ends at its limit, and says so.
#[test]
fn a_window_nobody_opens_is_not_waited_for_long() {
    let (run, _shared) = start();
    let mut t = Tester::attach_any(run);
    let error = t
        .connection_mut()
        .next_window()
        .expect_err("nothing opens one");
    assert!(
        error.to_string().contains("opened no window within 5s"),
        "{error}"
    );
    t.finish();
}

/// The user closes the only window: the application quits, a step after it fails with that, and
/// the test ends clean.
#[test]
fn a_window_the_user_closes_ends_the_application() {
    let (run, _shared) = start();
    let mut t = Tester::attach_any(run);
    let native = t.connection_mut().native_window().expect("it is open");
    assert!(native.simulate_close(), "nothing holds the window");
    let error = t
        .try_tap(&find::button("Later"))
        .expect_err("there is no window to tap in");
    assert!(
        error.to_string().contains("the window has closed"),
        "{error}"
    );
    assert!(t.connection_mut().native_window().is_none());
    let app = t.connection_mut().app().expect("the test goes on");
    assert!(!app.is_running(), "its last window closed");
    t.finish();
}

/// An application that quits from a button ends under the test, which ends clean.
#[test]
fn an_application_that_quits_ends_the_test_clean() {
    let (run, _shared) = start();
    let mut t = Tester::attach_any(run);
    // The act's own answer may be lost with the application that quit on it.
    let _ = t.try_tap(&find::button("Quit"));
    let app = t.connection_mut().app().expect("the test goes on");
    assert!(!app.is_running(), "the application quit");
    t.finish();
}

/// The runtime contains a panic of a handler, as it does for the user, and the step that made it
/// happen fails with it: a test does not go on past a broken button.
#[test]
fn a_panic_the_application_survives_fails_its_step() {
    let (run, _shared) = start();
    let mut t = Tester::attach_any(run);
    let error = t
        .try_tap(&find::button("Break"))
        .expect_err("the button's handler panicked");
    let why = "the application failed: a callback panicked: the button broke";
    assert!(error.to_string().contains(why), "{error}");

    t.tap(&find::button("Later"));
    t.expect(&find::text("Status: Rang"), matcher::exists());
    t.finish();
}

/// A failure no step was running for fails the end, whether the end tears the application down or
/// meets it as it quits by itself.
#[test]
fn a_panic_after_the_last_step_fails_the_end() {
    for quits in [false, true] {
        let (run, shared) = start();
        let mut t = Tester::attach_any(run);
        let _ = t.settle();
        shared.breaks.set(true);
        let app = shared.app.take().expect("the application is up");
        if quits {
            app.request_quit().expect("the loop takes the quit");
        }
        drop(app);
        let report = t.try_finish().expect_err("the state panics as it goes");
        let reasons = failed(&report.unpassed, "run");
        assert_eq!(reasons.len(), 1, "quits: {quits}, {report:?}");
        assert!(reasons[0].contains("the state broke"), "{reasons:?}");
    }
}

/// An application that cannot start says why.
#[test]
fn an_application_that_does_not_start_says_why() {
    let application = Application::new().on_ready(|_, _| panic!("no database"));
    let error = AppRun::try_start(application, Text::new("Hello"), HeadlessPlatform::new())
        .expect_err("it has no window");
    let why =
        "ended before it opened a window: the run failed: application on_ready callback panicked";
    assert!(error.to_string().contains(why), "{error}");
}

/// The run is over with its last connection: a call after it is refused, and another run starts
/// on the same thread.
#[test]
fn a_run_ends_with_its_last_connection() {
    let (mut run, shared) = start();
    let window = run.window().expect("it is connected");
    assert_eq!(run.finish(&run.end_checks()), [] as [UnpassedCheck; 0]);
    let error = run
        .wait(&Condition::Settled, Duration::ZERO)
        .expect_err("the test ended");
    assert!(error.to_string().contains("the test has ended"), "{error}");
    assert_eq!(run.window(), Ok(window));
    assert!(run.app().is_none() && run.advance(FRAME).is_err());
    shared.app.take();

    let (again, _shared) = start();
    Tester::attach_any(again).finish();
}

/// The application quits, and its window closes, on its own once the last step is over: neither
/// is a failure of the end that meets it halfway.
#[test]
fn an_application_that_quits_under_the_end_ends_the_test_clean() {
    let (run, shared) = start();
    let t = Tester::attach_any(run);
    let app = shared.app.take().expect("the application is up");
    app.request_quit().expect("the loop takes the quit");
    t.finish();

    let (mut run, shared) = start();
    let app = shared.app.take().expect("the application is up");
    app.request_quit().expect("the loop takes the quit");
    // The quit takes several turns: the audit's is the one the application goes in.
    run.app().expect("the test goes on").run_owner_turn();
    let unsettled = run.end_checks().settle(false);
    assert_eq!(run.finish(&unsettled), [], "nor of an audit alone");
}

/// The second window of an application, whose state panicked as the user closed it.
fn settings_that_broke() -> (Tester<AppRun>, AppRun, WindowId) {
    let (run, shared) = start();
    let mut main = Tester::attach_any(run);
    main.tap(&find::button("Settings"));
    let mut settings = main
        .connection_mut()
        .next_window()
        .expect("the button opened a window");
    let window = settings.window().expect("it is connected");
    shared.settings_break.set(true);
    let native = settings.native_window().expect("it is open");
    assert!(native.simulate_close(), "nothing holds the window");
    (main, settings, window)
}

/// A step fails for what broke in any window of the application, and says which window it was
/// where that is not the step's own. With no step left it fails the run, not the check of the end
/// that happened to come first.
#[test]
fn a_failure_names_the_window_it_happened_in() {
    let (mut main, mut settings, window) = settings_that_broke();
    let error = main
        .try_tap(&find::button("Fade"))
        .expect_err("the settings broke as they closed");
    let why = format!(
        "the application failed: in window {window}: a callback panicked: the settings broke"
    );
    assert!(error.to_string().contains(&why), "{error}");
    assert_eq!(settings.finish(&settings.end_checks()), [], "told once");
    main.finish();

    let (main, _settings, window) = settings_that_broke();
    let report = main
        .try_finish()
        .expect_err("the settings broke as they closed");
    let why = format!("in window {window}: a callback panicked: the settings broke");
    assert_eq!(failed(&report.unpassed, "run"), [why], "{report:?}");
    assert_eq!(report.unpassed.len(), 1, "{report:?}");
}

/// A timer rings in a window at rest, which is asked for a frame when it is due, and in one nobody
/// sees, which has no frames: there the loop gives the application its turn. No wait of the
/// test's keeps either window going.
/// Red-check: ask no window for a frame, and the resting one hears of the timer a tenth of a
/// second late, as one whose frames do not come.
/// ```diff
/// /crates/flui-runtime/src/ui_runtime/frame_clock.rs
///          if self.runs_frames() {
/// -            return self.next_wake();
/// +            return None;
/// ```
/// Red-check: give no turn at its deadline, and the covered one never does.
/// ```diff
/// src/app/runtime.rs
/// -            .chain([clipboard, raster_turn, way_back, background, freeing])
/// +            .chain([clipboard, raster_turn, way_back, freeing])
/// ```
#[test]
fn a_timer_rings_in_a_resting_window_and_in_a_covered_one() {
    for covered in [false, true] {
        let (run, shared) = start();
        let mut t = Tester::attach_any(run);
        t.tap(&find::button("Later"));
        let native = t.connection_mut().native_window().expect("it is open");
        native.simulate_occlusion(covered);
        // A window nobody sees may be late: its turns are paced.
        t.pump_for(if covered { LATER * 2 } else { LATER });
        assert_eq!(*shared.status.borrow(), "Rang", "covered: {covered}");
        native.simulate_occlusion(false);
        t.expect(&find::text("Status: Rang"), matcher::exists());
        t.finish();
    }
}

/// What the operating system opens the application with reaches it as it does a running one, and
/// a panic there, which ends the run, is what the next step fails with.
#[test]
fn a_panic_that_ends_the_run_is_what_the_next_step_says() {
    let opened = Rc::new(Cell::new(0));
    let count = Rc::clone(&opened);
    let application = Application::new().on_open_files(move |files: &[OpenedFile], _| {
        count.set(count.get() + files.len());
        assert!(files.len() == 1, "one note at a time");
    });
    let mut t = Tester::attach_any(AppRun::start(application, Text::new("Notes")));
    let open = |t: &mut Tester<AppRun>, files: &[&str]| {
        let files = files.iter().map(OpenedFile::new);
        let target = OpenTarget::Application;
        let app = t.connection_mut().app().expect("the test goes on");
        app.open(OpenedItems::bounded([], files, target, Launch::Running).0);
    };
    open(&mut t, &["/a.note"]);
    t.pump();
    assert_eq!(opened.get(), 1);

    open(&mut t, &["/b.note", "/c.note"]);
    let error = t
        .try_expect(&find::text("Notes"), matcher::exists())
        .expect_err("the application's own code ended it");
    let why = "the application failed: the run panicked: one note at a time";
    assert!(error.to_string().contains(why), "{error}");
    drop(error);
    let report = t.try_finish().expect_err("the run ended with a panic");
    let reasons = failed(&report.unpassed, "run");
    assert_eq!(reasons, ["the run panicked: one note at a time"]);
}

/// A panic that ended the run fails the end of each connection to it, whichever ends first, and
/// is no failure of the next run on the thread where nothing ended the first.
#[test]
fn a_panic_that_ended_a_run_is_told_of_that_run() {
    let broken = || {
        let ready = Rc::new(RefCell::new(None));
        let windows = Rc::clone(&ready);
        let application = Application::new()
            .on_ready(move |_, opens| drop(windows.replace(opens)))
            .on_open_files(|_: &[OpenedFile], _| panic!("no notes"));
        let mut run = AppRun::start(application, Text::new("Notes"));
        let windows: Windows = ready.take().expect("the runner opens windows");
        let second = windows.open(NewWindow::new(), Text::new("Second"));
        let other = run.next_window().expect("it opened");
        let files = [OpenedFile::new("/a.note")];
        let target = OpenTarget::Application;
        let app = run.app().expect("the test goes on");
        app.open(OpenedItems::bounded([], files, target, Launch::Running).0);
        app.run_owner_turn();
        drop(second);
        (run, other)
    };
    let (mut first, other) = broken();
    let unpassed = first.finish(&first.end_checks());
    assert_eq!(failed(&unpassed, "run"), ["the run panicked: no notes"]);
    drop(other);

    drop(broken());
    let run = AppRun::start(Application::new(), Text::new("Hello"));
    Tester::attach_any(run).finish();
}

/// The application's own handler of frame failures hears them beside the test, and a check the
/// run cannot make is not passed over.
#[test]
fn the_applications_own_handler_still_hears_its_failures() {
    let heard = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&heard);
    let handlers = FrameFailureHandlerFactory::new(move || {
        let count = Arc::clone(&count);
        FrameFailureHandler::new(move |_| {
            count.fetch_add(1, Ordering::Relaxed);
        })
    });
    let application = Application::new().config(AppConfig::new().frame_failure_handler(handlers));
    let root =
        RawButton::new(Text::new("Break")).on_pressed(|_| -> () { panic!("the button broke") });
    let mut t = Tester::attach_any(AppRun::start(application, root));
    t.try_tap(&find::button("Break"))
        .expect_err("the button's handler panicked");
    assert_eq!(heard.load(Ordering::Relaxed), 1);

    let run = t.connection_mut();
    let asked = run
        .end_checks()
        .semantics(true)
        .drop_ledger(true)
        .left_behind(true);
    let unread: Vec<_> = run
        .finish(&asked)
        .iter()
        .map(|unpassed| {
            let check = unpassed.check();
            let unread = matches!(check.outcome, Outcome::CannotVerify { .. });
            (check.name.clone(), unread)
        })
        .collect();
    assert_eq!(
        unread,
        [
            ("semantics".to_owned(), true),
            ("drop_ledger".to_owned(), true),
            ("left_behind".to_owned(), true)
        ]
    );
}

/// A box that follows the size of its text, and breaks as it comes to rest at the authored size after a
/// larger one: frames after the one the text is given back in.
#[derive(Clone, StatelessView)]
struct BreaksOnReturn(Rc<Cell<bool>>);

impl StatelessView for BreaksOnReturn {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let sizing = MediaQuery::text_sizing_of(ctx)
            .expect("the window tells its sizing")
            .kind();
        let is_large = matches!(sizing, TextSizingKind::Linear(factor) if factor > 1.0);
        let was_large = self.0.replace(is_large);
        let returns = was_large && !is_large;
        Center::new().child(
            AnimatedSize::new()
                .on_end(move |_| assert!(!returns, "the return broke"))
                .child(Text::new("Save")),
        )
    }
}

/// The audit gives the window back the text it had, and an application that panics in the frames of that
/// fails the audit, though every scale of it passed: no call after it would say so.
#[test]
fn a_view_that_breaks_as_an_audit_gives_its_text_back_fails_the_audit() {
    let run = AppRun::start(Application::new(), BreaksOnReturn(Rc::default()));
    let mut t = Tester::attach_any(run);
    let error = t
        .try_audit_text_scale(&[2.0])
        .expect_err("the view broke once the scale was judged");
    assert!(error.to_string().contains("the return broke"), "{error}");
}

/// The runner composes both halves of settledness (`HostHalf::Complete`), so `wait.settled` on
/// an idle `AppRun` reports `SettleScope::Complete` and `WaitEnd::Satisfied`.
#[test]
fn app_run_wait_settled_reports_complete_scope() {
    use flui_protocol::wait::{SettleScope, WaitEnd};

    let run = AppRun::start(Application::new(), Text::new("Ready"));
    let mut t = Tester::attach_any(run);
    let outcome = t
        .connection_mut()
        .wait(&Condition::Settled, Duration::from_secs(1))
        .expect("wait succeeded");
    assert_eq!(outcome.scope, SettleScope::Complete);
    assert_eq!(outcome.end, WaitEnd::Satisfied);
    t.finish();
}

/// In-flight background compute work keeps `wait.settled` unsettled with
/// `UnsettledReason::Background` (`ClearedBy::Outside`) and `SettleScope::Complete` until the
/// executor finishes the job and wakes the owner.
#[test]
fn app_run_wait_settled_waits_for_in_flight_background_work() {
    use flui_app::DeterministicExecutors;
    use flui_protocol::wait::{ClearedBy, SettleScope, UnsettledReason, WaitEnd};
    use flui_view::LifecycleContextExt as _;
    use flui_view::background::{BackgroundCapability, BackgroundTask};

    #[derive(Clone, StatefulView)]
    struct SpawnsWork(Rc<RefCell<Option<BackgroundTask<i32>>>>);

    struct SpawnsWorkState;

    impl StatefulView for SpawnsWork {
        type State = SpawnsWorkState;

        fn create_state(&self, ctx: &dyn LifecycleContext) -> SpawnsWorkState {
            let background = ctx
                .capability::<BackgroundCapability>()
                .expect("AppRun provides BackgroundCapability");
            *self.0.borrow_mut() = Some(background.compute(|| 7));
            SpawnsWorkState
        }
    }

    impl ViewState<SpawnsWork> for SpawnsWorkState {
        fn build(&self, _view: &SpawnsWork, _ctx: &dyn BuildContext) -> impl IntoView {
            Text::new("Working")
        }
    }

    let det = DeterministicExecutors::new();
    let app = Application::new().config(AppConfig::new().executors(det.host_executors()));
    let task = Rc::new(RefCell::new(None));
    let mut t = Tester::attach_any(AppRun::start(app, SpawnsWork(Rc::clone(&task))));

    let blocked = t
        .connection_mut()
        .wait(&Condition::Settled, Duration::from_millis(100))
        .expect("wait returned outcome");
    assert_eq!(blocked.scope, SettleScope::Complete);
    assert_eq!(blocked.end, WaitEnd::Unsatisfied);
    assert!(
        blocked.unsettled.iter().any(|cause| {
            cause.reason == UnsettledReason::Background && cause.cleared_by == ClearedBy::Outside
        }),
        "expected Background/Outside cause, got {:?}",
        blocked.unsettled
    );

    det.run_until_idle();
    let settled = t
        .connection_mut()
        .wait(&Condition::Settled, Duration::from_secs(1))
        .expect("wait returned outcome");
    assert_eq!(settled.scope, SettleScope::Complete);
    assert_eq!(settled.end, WaitEnd::Satisfied);
    assert_eq!(
        task.borrow_mut().as_mut().expect("task spawned").poll(),
        Some(Ok(7))
    );
    t.finish();
}

/// A durable `Application::service` stays on the IO lane for the lifetime of the application and
/// must not keep `wait.settled` permanently unsettled.
#[test]
fn app_run_durable_service_does_not_block_wait_settled() {
    use flui_app::{ServiceDefinition, ServiceLifetime};
    use flui_protocol::wait::{SettleScope, WaitEnd};

    let service = ServiceDefinition::new(
        "heartbeat",
        ServiceLifetime::StopsWithLastWindow,
        |ctx| {
            Box::pin(async move {
                ctx.cancellation().cancelled().await;
            })
        },
    );
    let app = Application::new().config(AppConfig::new().service(service));
    let mut t = Tester::attach_any(AppRun::start(app, Text::new("Alive")));
    let outcome = t
        .connection_mut()
        .wait(&Condition::Settled, Duration::from_secs(1))
        .expect("wait succeeded");
    assert_eq!(outcome.scope, SettleScope::Complete);
    assert_eq!(outcome.end, WaitEnd::Satisfied);
    t.finish();
}
