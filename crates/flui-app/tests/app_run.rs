//! A whole application driven through a [`Tester`] over its connection
//! ([`AppRun`]): its start, a timer and an animation on the run's virtual clock, a second window
//! with a tester of its own, a window the user closes and an application that quits or panics
//! under the test.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use flui_app::testing::AppRun;
use flui_app::{AppConfig, AppHandle, Application, ExitPolicy};
use flui_native::testing::HeadlessPlatform;
use flui_protocol::client::{Connection as _, FRAME, VirtualClock as _};
use flui_protocol::report::{Outcome, UnpassedCheck};
use flui_protocol::wait::Condition;
use flui_scheduler::{AsyncDriver, TaskToken, TimerHandle};
use flui_testing::scenario::{Tester, find, matcher};
use flui_view::{
    BuildContext, IntoView, LifecycleContext, NewWindow, OpenWindow, RebuildHandle, RebuildReason,
    StatefulView, ViewExt as _, ViewState, Windows,
};
use flui_widgets::{AnimatedOpacity, Column, RawButton, Text};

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
            Box::new(move || {
                let window = windows
                    .open(
                        NewWindow::new().title("Settings"),
                        RawButton::new(Text::new("Dark mode")).on_pressed({
                            let say = Rc::clone(&say);
                            move |_| say("Dark")
                        }),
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

/// A wait of five seconds, one that is met and one that runs out, costs the frames it runs and no
/// second of the test's own time.
pub(crate) fn app_run_waits_in_virtual_time() {
    let (run, _shared) = start();
    let mut t = Tester::attach_any(run);
    t.tap(&find::button("Later"));
    let before = t.connection_mut().now().time;
    let from = Instant::now();
    t.expect(&find::text("Status: Rang"), matcher::exists());
    let rang = t.connection_mut().now().time - before;
    assert!(
        rang > LATER - Duration::from_millis(500) && rang < LATER + Duration::from_millis(100),
        "the timer rang when it was due: {rang:?}"
    );
    t.try_expect(&find::text("Status: Never"), matcher::exists())
        .expect_err("nothing says so");
    let waited = t.connection_mut().now().time - before;
    let took = from.elapsed();
    assert!(
        waited >= Duration::from_secs(9),
        "both waits held out: {waited:?}"
    );
    assert!(
        took < Duration::from_millis(100),
        "they took {took:?} of the test"
    );
    t.finish();
}

/// A frame of the run is one refresh of its screen: an animation has one at each, and an
/// application at rest none.
pub(crate) fn an_animation_has_a_frame_at_each_refresh() {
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
pub(crate) fn a_window_opened_later_has_a_tester_of_its_own() {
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
pub(crate) fn a_window_nobody_opens_is_not_waited_for_long() {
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
pub(crate) fn a_window_the_user_closes_ends_the_application() {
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
pub(crate) fn an_application_that_quits_ends_the_test_clean() {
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
pub(crate) fn a_panic_the_application_survives_fails_its_step() {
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

/// A failure no step was running for fails the end.
pub(crate) fn a_panic_after_the_last_step_fails_the_end() {
    let (run, shared) = start();
    let mut t = Tester::attach_any(run);
    let _ = t.settle();
    shared.breaks.set(true);
    let report = t.try_finish().expect_err("the state panics as it goes");
    let reasons = failed(&report.unpassed, "run");
    assert_eq!(reasons.len(), 1, "{report:?}");
    assert!(reasons[0].contains("the state broke"), "{reasons:?}");
}

/// An application that cannot start says why.
pub(crate) fn an_application_that_does_not_start_says_why() {
    let application = Application::new().on_ready(|_, _| panic!("no database"));
    let error = AppRun::try_start(application, Text::new("Hello"), HeadlessPlatform::new())
        .expect_err("it has no window");
    let why =
        "ended before it opened a window: the run failed: application on_ready callback panicked";
    assert!(error.to_string().contains(why), "{error}");
}

/// The run is over with its last connection: a call after it is refused, and another run starts
/// on the same thread.
pub(crate) fn a_run_ends_with_its_last_connection() {
    let (mut run, shared) = start();
    let window = run.window().expect("it is connected");
    assert!(run.finish(&run.end_checks()).is_empty());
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
