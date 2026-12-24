//! What an application whose window nobody sees goes on doing (ADR-0507): its
//! timers, tasks and posted work run without the frames the window system no
//! longer gives the window, and it asks for no more turns than its pace. Each
//! row runs a whole application on the headless platform, whose windows get no
//! frame while they are covered, minimized or suspended.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::task::{Poll, Waker};
use std::time::Duration;

use flui_app::testing::{HeadlessRun, HeadlessRunHandle, StandInRenderer};
use flui_app::{AppConfig, Application, ExitPolicy};
use flui_foundation::sync::CrossThreadMutex;
use flui_foundation::{ManualClock, MonotonicClock};
use flui_native::testing::{HeadlessHostWindow, HeadlessPlatform};
use flui_painting::styling::Color;
use flui_platform::{WindowExecutionState, WindowMode};
use flui_scheduler::{AsyncDriver, TaskToken, TimerHandle};
use flui_view::prelude::*;
use flui_widgets::ColoredBox;

/// The time between two turns of a runtime without frames.
const PACE: Duration = Duration::from_millis(16);

/// Longer than the renderer keeps its transient pools after a frame, for whose
/// release it asks the owner for a turn.
const IDLE: Duration = Duration::from_secs(30);

/// What the mounted root gives the test: where its tasks run and its timer.
#[derive(Clone, Default)]
struct Reached {
    services: Rc<RefCell<Option<(AsyncDriver, TimerHandle)>>>,
    rebuild: Rc<RefCell<Option<RebuildHandle>>>,
    window: Rc<RefCell<Option<flui_view::WindowHandle>>>,
    tasks: Rc<RefCell<Vec<TaskToken>>>,
    /// How red the window is.
    shade: Rc<Cell<u8>>,
}

impl Reached {
    /// Run `task` on the runtime of the root.
    fn spawn(&self, task: impl FnOnce(TimerHandle) -> flui_scheduler::BoxedTask) {
        let services = self.services.borrow();
        let (driver, timer) = services.as_ref().expect("the root mounted");
        let token = driver.spawn_local(task(timer.clone()));
        self.tasks.borrow_mut().push(token);
    }

    /// Count `ticks` of a timer of `period`.
    fn tick(&self, period: Duration) -> Rc<Cell<u32>> {
        let ticks = Rc::new(Cell::new(0));
        let counted = Rc::clone(&ticks);
        self.spawn(move |timer| {
            Box::pin(async move {
                loop {
                    timer.sleep(period).await;
                    counted.set(counted.get() + 1);
                }
            })
        });
        ticks
    }
}

#[derive(Clone, StatefulView)]
struct Root {
    reached: Reached,
}

struct RootState {
    reached: Reached,
}

impl StatefulView for Root {
    type State = RootState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        RootState {
            reached: self.reached.clone(),
        }
    }
}

impl ViewState<Root> for RootState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        let driver = ctx.async_driver().expect("the runtime runs tasks");
        let timer = ctx.timer().expect("the runtime keeps time");
        self.reached.services.replace(Some((driver, timer)));
        self.reached.rebuild.replace(Some(ctx.rebuild_handle()));
        self.reached.window.replace(ctx.window());
    }

    fn build(&self, _view: &Root, _ctx: &dyn BuildContext) -> impl IntoView {
        ColoredBox::new(Color::rgb(self.reached.shade.get(), 0, 0))
    }

    fn dispose(&mut self) {
        self.reached.services.replace(None);
        self.reached.tasks.borrow_mut().clear();
    }
}

/// A number on its way to a task, and the task's waker while it waits.
#[derive(Default)]
struct Mail(CrossThreadMutex<(Option<u32>, Option<Waker>)>);

/// Another thread sends 7, and has ended when this returns.
fn send(mail: &Arc<Mail>) {
    let mail = Arc::clone(mail);
    std::thread::spawn(move || {
        let waker = {
            let mut slot = mail.0.lock();
            slot.0 = Some(7);
            slot.1.take()
        };
        waker.expect("the task waits").wake();
    })
    .join()
    .expect("the thread ends");
}

struct Started {
    run: Rc<HeadlessRunHandle>,
    window: HeadlessHostWindow,
    renderer: StandInRenderer,
    reached: Reached,
    clock: ManualClock,
}

impl Started {
    fn new() -> Self {
        let reached = Reached::default();
        let clock = ManualClock::new();
        let application =
            Application::new().config(AppConfig::new().exit_policy(ExitPolicy::OnLastWindowClosed));
        let root = Root {
            reached: reached.clone(),
        };
        let run =
            HeadlessRun::start_on_clock(application, root, HeadlessPlatform::new(), clock.clone());
        run.run_owner_turn();
        let window = run.open_windows().pop().expect("the main window opened");
        let renderer = run.renderer(&window).expect("the window renders");
        assert!(renderer.frames_presented() > 0, "the main window presented");
        Self {
            run: Rc::new(run),
            window,
            renderer,
            reached,
            clock,
        }
    }

    /// A task that waits for a number from another thread, and what it got.
    fn wait_for_mail(&self) -> (Arc<Mail>, Rc<Cell<Option<u32>>>) {
        let mail = Arc::new(Mail::default());
        let got = Rc::new(Cell::new(None));
        let (receiver, answer) = (Arc::clone(&mail), Rc::clone(&got));
        self.reached.spawn(move |_| {
            Box::pin(std::future::poll_fn(move |cx| {
                let mut slot = receiver.0.lock();
                let Some(sent) = slot.0 else {
                    slot.1 = Some(cx.waker().clone());
                    return Poll::Pending;
                };
                answer.set(Some(sent));
                Poll::Ready(())
            }))
        });
        (mail, got)
    }

    /// The turns that are asked for now, as a native loop gives them before it
    /// waits: one serves the work of windows or the application, and asks for
    /// the next. A drive that nothing asked for does nothing.
    fn turn(&self) {
        for _ in 0..8 {
            self.run.run_owner_turn();
        }
    }

    /// The turns the loop gives for `time` of the run's clock, as a native loop
    /// does: it sleeps until the owner's turn deadline or the end of the time,
    /// and asks no window for a frame. Answers how many it gave.
    fn pass(&self, time: Duration) -> u32 {
        let end = self.clock.now() + time;
        let mut turns = 0;
        self.turn();
        while let Some(due) = self.run.turn_deadline().filter(|due| *due <= end) {
            self.clock
                .advance(due.saturating_duration_since(self.clock.now()));
            self.run.run_owner_turn_at(self.clock.now());
            self.turn();
            turns += 1;
            assert!(turns < 10_000, "the loop spins at {due:?}");
        }
        self.clock
            .advance(end.saturating_duration_since(self.clock.now()));
        turns
    }
}

/// A way for a window to put nothing on the screen, and back.
type Hiding = (&'static str, fn(&Started, bool));

const HIDINGS: [Hiding; 3] = [
    ("covered", |app, away| app.window.simulate_occlusion(away)),
    ("minimized", |app, away| {
        let mode = if away {
            WindowMode::Minimized
        } else {
            WindowMode::Normal
        };
        let window = app.reached.window.borrow();
        let window = window.as_ref().expect("the root mounted");
        window.set_mode(mode).expect("the window minimizes");
        app.turn();
    }),
    ("suspended", |app, away| {
        app.window.simulate_execution_state(if away {
            WindowExecutionState::Suspended
        } else {
            WindowExecutionState::Running
        });
    }),
];

/// A periodic timer goes on while its window is not seen, and no frame is drawn
/// for it. A tick takes a turn, and its wake asks for one more.
///
/// Red-check: leave the runtimes without frames out of the owner's turn, or
/// their deadlines out of its turn deadline, and the count stands still.
pub(crate) fn a_timer_goes_on_in_a_window_nobody_sees() {
    for (how, set) in HIDINGS {
        let app = Started::new();
        let ticks = app.reached.tick(Duration::from_secs(1));
        app.turn();
        set(&app, true);
        // Past the turn the hiding asks for.
        app.pass(PACE);
        let drawn = app.renderer.frames_presented();

        let turns = app.pass(Duration::from_millis(5_500));
        assert_eq!(ticks.get(), 5, "{how}: a tick a second");
        assert!(turns <= 10, "{how}: {turns} turns for five ticks");
        assert_eq!(app.renderer.frames_presented(), drawn, "{how}: no frame");

        set(&app, false);
        app.turn();
        // Past the turn that gives the renderer's idle pools back.
        app.pass(IDLE);
        assert_eq!(
            app.run.turn_deadline(),
            None,
            "{how}: seen again, its frames serve the timer"
        );
        assert!(app.run.wake_deadline().is_some(), "{how}: and wake for it");
    }
}

/// What another thread finished reaches the application at once, its window
/// covered: the first turn waits for no pace.
///
/// Red-check: leave the owner's turn out of the runtime's wake.
pub(crate) fn a_task_woken_from_a_thread_runs_in_a_covered_window() {
    let app = Started::new();
    let (mail, got) = app.wait_for_mail();
    app.turn();
    app.window.simulate_occlusion(true);
    app.turn();
    // Past the pace of the turn the covering itself asked for.
    app.clock.advance(PACE);

    send(&mail);
    app.turn();
    assert_eq!(got.get(), Some(7));
}

/// Work queued by a frame of a window that is covered before its next one is
/// done.
///
/// Red-check: ask for no turn when the frames go off.
pub(crate) fn work_queued_before_the_window_is_covered_is_done() {
    let app = Started::new();
    let (mail, got) = app.wait_for_mail();
    app.turn();
    // The covering comes before the turn that would serve the wake.
    send(&mail);
    assert_eq!(got.get(), None);
    app.window.simulate_occlusion(true);
    app.pass(PACE);
    assert_eq!(got.get(), Some(7));
}

/// Code of a covered window's runtime that runs the loop itself, as a modal loop
/// of the system does, is not entered again meanwhile, and what woke in there
/// is served after it.
///
/// Red-check: run the runtimes' turns without asking whether one is on the
/// stack, and its turn inside its own code is refused as a defect.
pub(crate) fn a_turn_inside_the_runtimes_own_code_is_given_again_after_it() {
    let app = Started::new();
    let (mail, got) = app.wait_for_mail();
    app.turn();
    app.window.simulate_occlusion(true);
    app.pass(PACE);
    let (run, answer) = (Rc::clone(&app.run), Rc::clone(&got));
    let ran = Rc::new(Cell::new(false));
    let running = Rc::clone(&ran);
    app.reached.spawn(move |timer| {
        Box::pin(async move {
            timer.sleep(PACE * 4).await;
            send(&mail);
            for _ in 0..8 {
                run.run_owner_turn();
            }
            assert_eq!(answer.get(), None, "the task's own runtime waits");
            running.set(true);
        })
    });
    app.pass(PACE * 6);
    assert!(ran.get(), "the task ran the loop");
    assert_eq!(got.get(), Some(7));
}

/// A task that asks for its next poll at once takes one turn a pace and not
/// the whole processor.
///
/// Red-check: admit every turn.
pub(crate) fn a_restless_task_is_paced_in_a_covered_window() {
    let app = Started::new();
    app.window.simulate_occlusion(true);
    let polls = Rc::new(Cell::new(0_u32));
    let counted = Rc::clone(&polls);
    app.reached.spawn(move |_| {
        Box::pin(std::future::poll_fn(move |cx| {
            counted.set(counted.get() + 1);
            cx.waker().wake_by_ref();
            Poll::Pending
        }))
    });
    app.pass(PACE * 100);
    let polled = polls.get();
    assert!((90..=110).contains(&polled), "{polled} polls in 100 paces");
}

/// A covered window with nothing to do lets the loop sleep.
///
/// Red-check: have a turn without frames ask for the next.
pub(crate) fn an_idle_covered_window_asks_for_no_turns() {
    let app = Started::new();
    app.window.simulate_occlusion(true);
    app.pass(IDLE);
    assert_eq!(app.run.turn_deadline(), None);
    assert_eq!(app.run.wake_deadline(), None);
    assert_eq!(app.pass(Duration::from_secs(60)), 0);
}

/// What changed while the window was covered is on it in its first frame, and
/// the window drew nothing for it before.
///
/// Red-check: have the simulated window system forget the frame it was asked
/// for, or the runtime take the redraw for done.
pub(crate) fn a_change_made_unseen_is_drawn_when_the_window_is_seen() {
    let app = Started::new();
    app.window.simulate_occlusion(true);
    app.turn();
    let drawn = app.renderer.frames_presented();
    app.reached.shade.set(200);
    app.reached
        .rebuild
        .borrow()
        .as_ref()
        .expect("the root mounted")
        .schedule(RebuildReason::StateChange);
    app.pass(PACE * 4);
    assert_eq!(app.renderer.frames_presented(), drawn, "nobody sees it");

    app.window.simulate_occlusion(false);
    app.turn();
    assert!(app.renderer.frames_presented() > drawn);
}
