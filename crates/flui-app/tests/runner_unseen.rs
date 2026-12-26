//! What an application whose window nobody sees goes on doing (ADR-0507): its
//! timers, tasks and posted work run without the frames the window system no
//! longer gives the window, and it asks for no more turns than its pace. Each
//! row runs a whole application on the headless platform, whose windows get no
//! frame while they are covered, minimized or suspended, or while it is told to
//! hold their frames and say nothing.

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
use flui_view::{BoxedView, ViewExt};
use flui_widgets::ColoredBox;

/// The time between two turns of a runtime without frames.
const PACE: Duration = Duration::from_millis(16);

/// The longest a window's work waits for its frame.
const FRAME_WAIT: Duration = Duration::from_millis(100);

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
    haptics: Rc<RefCell<Option<flui_interaction::haptics::HapticsHandle>>>,
    /// Show a card to drag over a spring-loaded target, and count the springs.
    desk: Rc<Cell<bool>>,
    sprung: Rc<Cell<u32>>,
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
        self.reached.haptics.replace(ctx.haptics());
    }

    fn build(&self, _view: &Root, _ctx: &dyn BuildContext) -> impl IntoView {
        if self.reached.desk.get() {
            return desk(&self.reached.sprung);
        }
        ColoredBox::new(Color::rgb(self.reached.shade.get(), 0, 0))
            .into_view()
            .boxed()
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

    /// A frame of the window, which it asks for as at a deadline.
    fn frame(&self) {
        flui_platform::PlatformWindow::request_redraw(&self.window);
        self.turn();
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

impl Started {
    /// The window system gives the window no frame and says nothing of it, and
    /// the runtime has waited long enough to know.
    fn stop_the_frames(&self) {
        self.window.simulate_frames_held(true);
        self.redden(100);
        self.pass(FRAME_WAIT);
    }

    /// Change what the window shows.
    fn redden(&self, shade: u8) {
        self.reached.shade.set(shade);
        self.reached
            .rebuild
            .borrow()
            .as_ref()
            .expect("the root mounted")
            .schedule(RebuildReason::StateChange);
    }

    /// A task of the window's runtime runs the loop itself, and `mail` wakes
    /// another in there, which gets it once the first has let go.
    fn run_the_loop_inside_a_task(&self, mail: Arc<Mail>, got: &Rc<Cell<Option<u32>>>) {
        let (run, answer) = (Rc::clone(&self.run), Rc::clone(got));
        let ran = Rc::new(Cell::new(false));
        let running = Rc::clone(&ran);
        self.reached.spawn(move |timer| {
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
        self.pass(PACE * 6);
        assert!(ran.get(), "the task ran the loop");
        assert_eq!(got.get(), Some(7));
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
        app.frame();
        let due = app.run.wake_deadline().expect("the timer wakes the loop");
        assert_eq!(
            app.run.turn_deadline(),
            Some(due + FRAME_WAIT),
            "{how}: seen again, its frames serve the timer, and a turn only where none comes"
        );
    }
}

/// A window system that gives a window no frame, and does not say that nobody
/// sees it, holds up its first tick alone, and by a tenth of a second.
///
/// Red-check: serve the runtimes without frames alone, and the count stands
/// still; or wait for a frame at each tick, and every one is late.
pub(crate) fn a_timer_goes_on_in_a_window_whose_frames_do_not_come() {
    let app = Started::new();
    let ticks = app.reached.tick(Duration::from_secs(1));
    app.turn();
    app.window.simulate_frames_held(true);
    let drawn = app.renderer.frames_presented();

    app.pass(Duration::from_secs(1));
    assert_eq!(ticks.get(), 0, "the frame may still come");
    app.pass(FRAME_WAIT);
    assert_eq!(ticks.get(), 1);
    app.pass(Duration::from_secs(1));
    assert_eq!(ticks.get(), 2, "the next is on time");
    let turns = app.pass(Duration::from_secs(5));
    assert_eq!(ticks.get(), 7);
    assert!(turns <= 10, "{turns} turns for five ticks");
    assert_eq!(app.renderer.frames_presented(), drawn, "no frame");

    // A frame gives the work back to the frames, after the one turn that was
    // owed to the pace when it came.
    app.window.simulate_frames_held(false);
    app.frame();
    assert_eq!(app.pass(PACE), 1);
    let due = app.run.wake_deadline().expect("the timer wakes the loop");
    assert_eq!(app.run.turn_deadline(), Some(due + FRAME_WAIT));
}

/// What another thread finished waits a tenth of a second for the frame it
/// asked for, and nothing after it does until a frame comes.
///
/// Red-check: count deadlines alone, or ask for a turn only while the frames
/// are off.
pub(crate) fn a_woken_task_runs_in_a_window_whose_frames_do_not_come() {
    let app = Started::new();
    let (first, got_first) = app.wait_for_mail();
    let (second, got_second) = app.wait_for_mail();
    app.turn();
    app.window.simulate_frames_held(true);

    send(&first);
    app.turn();
    assert_eq!(got_first.get(), None, "the frame may still come");
    app.pass(FRAME_WAIT);
    assert_eq!(got_first.get(), Some(7));

    // Past the pace of that turn.
    app.clock.advance(PACE);
    send(&second);
    app.turn();
    assert_eq!(got_second.get(), Some(7), "at once");
}

/// A frame is asked for once, so what is queued behind one that does not come
/// asks for nothing more: the wait for the frame itself has to end.
///
/// Red-check: wait on deadlines and on ready work alone.
pub(crate) fn work_queued_behind_a_frame_that_does_not_come_is_done() {
    let app = Started::new();
    let (mail, got) = app.wait_for_mail();
    app.turn();
    app.window.simulate_frames_held(true);
    app.redden(100);
    app.turn();
    let bound = app.clock.now() + FRAME_WAIT;
    assert_eq!(
        app.run.turn_deadline(),
        Some(bound),
        "the loop sleeps so long"
    );

    app.clock.advance(FRAME_WAIT / 2);
    send(&mail);
    app.pass(FRAME_WAIT / 2);
    assert_eq!(got.get(), Some(7));
}

/// A frame that is only late serves its work itself, and the owner's turn that
/// was to stand in for it is given up.
///
/// Red-check: leave the frame out of the wait, and the deadline stays.
pub(crate) fn a_late_frame_serves_its_own_work() {
    let app = Started::new();
    let (mail, got) = app.wait_for_mail();
    app.turn();
    app.window.simulate_frames_held(true);
    send(&mail);
    app.pass(FRAME_WAIT / 2);
    assert_eq!(got.get(), None);
    assert!(app.run.turn_deadline().is_some());
    app.window.simulate_frames_held(false);
    app.turn();
    assert_eq!(got.get(), Some(7));
    app.pass(IDLE);
    assert_eq!(app.run.turn_deadline(), None);
}

/// What changed while the frames did not come is on the window in the first
/// one that does, though the frame asked for the change was asked for before.
///
/// Red-check: go on without frames once a window is given one.
pub(crate) fn a_change_made_without_frames_is_drawn_once_they_come() {
    let app = Started::new();
    app.stop_the_frames();
    let drawn = app.renderer.frames_presented();
    app.redden(200);
    app.pass(FRAME_WAIT * 4);
    assert_eq!(app.renderer.frames_presented(), drawn, "no frame");

    app.window.simulate_frames_held(false);
    app.turn();
    assert!(app.renderer.frames_presented() > drawn);
}

/// A window seen again waits for its first frame, however long work waited for
/// one before it was covered, and whether the owner's turns served it by then:
/// AppKit tells that a window is covered up to a second after its last frame.
///
/// Red-check: keep the wait, or that the frames were withheld, as they go off
/// and come back.
pub(crate) fn a_window_seen_again_waits_for_its_first_frame() {
    for told_late in [false, true] {
        let app = Started::new();
        let (first, got_first) = app.wait_for_mail();
        let (second, got_second) = app.wait_for_mail();
        app.turn();
        app.window.simulate_frames_held(true);
        send(&first);
        app.turn();
        if told_late {
            app.pass(FRAME_WAIT * 4);
            assert_eq!(got_first.get(), Some(7), "no frame came");
        }
        app.window.simulate_occlusion(true);
        app.pass(FRAME_WAIT * 4);
        assert_eq!(got_first.get(), Some(7), "nobody sees the window");

        send(&second);
        app.window.simulate_occlusion(false);
        app.turn();
        assert_eq!(
            got_second.get(),
            None,
            "{told_late}: the frame may still come"
        );
        app.pass(FRAME_WAIT);
        assert_eq!(got_second.get(), Some(7), "{told_late}");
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
    app.run_the_loop_inside_a_task(mail, &got);
}

/// The same in a window whose frames do not come.
///
/// Red-check: owe the turn only to a runtime whose frames are off.
pub(crate) fn a_turn_inside_a_runtime_without_word_of_its_frames_is_given_again() {
    let app = Started::new();
    let (mail, got) = app.wait_for_mail();
    app.turn();
    app.stop_the_frames();
    app.run_the_loop_inside_a_task(mail, &got);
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
    app.redden(200);
    app.pass(PACE * 4);
    assert_eq!(app.renderer.frames_presented(), drawn, "nobody sees it");

    app.window.simulate_occlusion(false);
    app.turn();
    assert!(app.renderer.frames_presented() > drawn);
}

/// What a native loop does over `time` of the system's clock, which the deadlines of a runtime's
/// haptics and drags are read on: it sleeps to the wake deadline, then the window gets a frame.
/// Answers how many frames it gave.
fn native_loop(run: &HeadlessRunHandle, window: &HeadlessHostWindow, time: Duration) -> u32 {
    let end = std::time::Instant::now() + time;
    let mut frames = 0;
    while let Some(due) = run.wake_deadline().filter(|due| *due <= end) {
        let now = std::time::Instant::now();
        if now >= end {
            break;
        }
        std::thread::sleep(due.saturating_duration_since(now));
        flui_platform::PlatformWindow::request_redraw(window);
        for _ in 0..8 {
            run.run_owner_turn();
        }
        frames += 1;
    }
    frames
}

fn on_the_system_clock(reached: &Reached) -> (HeadlessRunHandle, HeadlessHostWindow) {
    let application =
        Application::new().config(AppConfig::new().exit_policy(ExitPolicy::OnLastWindowClosed));
    let root = Root {
        reached: reached.clone(),
    };
    let run = HeadlessRun::start(application, root);
    run.run_owner_turn();
    let window = run.open_windows().pop().expect("the main window opened");
    native_loop(&run, &window, Duration::from_millis(500));
    (run, window)
}

/// A haptic queued for a frame that presents nothing is resolved once its deadline is over: the
/// wake its deadline asks for serves it, and the loop then sleeps.
#[test]
fn r1a_a_haptic_whose_frame_presents_nothing_lets_the_loop_sleep() {
    use flui_platform::HapticFeedback;
    use flui_platform::haptics::{HapticOutcome, HapticRequest, HapticTiming};

    let reached = Reached::default();
    let (run, window) = on_the_system_clock(&reached);
    let haptics = reached.haptics.borrow().clone().expect("mounted");
    let heard = Rc::new(RefCell::new(Vec::new()));
    let hears = Rc::clone(&heard);
    let _observer = haptics.observe(move |_, outcome| hears.borrow_mut().push(outcome));
    let asked = haptics.perform(
        HapticFeedback::Drop,
        HapticRequest::new(HapticTiming::FramePresented),
    );
    assert!(matches!(asked, HapticOutcome::Queued(_)), "{asked:?}");
    let frames = native_loop(&run, &window, Duration::from_millis(500));
    assert!(
        frames < 20,
        "{frames} frames in half a second; heard {:?}",
        heard.borrow()
    );
    assert_eq!(*heard.borrow(), [HapticOutcome::Suppressed]);
}

fn desk(sprung: &Rc<Cell<u32>>) -> BoxedView {
    use flui_interaction::drag::{DragItem, SpringLoading};
    use flui_platform::transfer::data::TransferActions;
    use flui_widgets::{
        Column, CommandAppearance, DragCommands, Draggable, DropCommands, DropTarget, SizedBox,
        Text,
    };

    let card = Draggable::try_new(
        DragCommands::new(CommandAppearance::new("Cut card", Text::new("x"))),
        || vec![DragItem::new().with_value("card")],
        SizedBox::new(200.0, 40.0).child(Text::new("card")),
    )
    .expect("the card's label names it");
    let sprung = Rc::clone(sprung);
    let target = DropTarget::try_new(
        DropCommands::new(CommandAppearance::new("Paste into target", Text::new("v"))),
        |drag| drag.value::<&'static str>().map(|_| TransferActions::MOVE),
        |_hover| {
            SizedBox::new(200.0, 40.0)
                .child(Text::new("target"))
                .into_view()
                .boxed()
        },
    )
    .expect("the target's label names it")
    .spring_loaded(
        SpringLoading {
            delay: Duration::from_millis(300),
        },
        move |_ctx, _drag| sprung.set(sprung.get() + 1),
    );
    flui_widgets::Align::new(flui_painting::Alignment::TOP_LEFT)
        .child(Column::new((card, target)))
        .into_view()
        .boxed()
}

/// A drag that rests over a spring-loaded target springs it at its deadline, with no input after.
#[test]
fn r1b_a_drag_at_rest_springs_its_target() {
    use flui_foundation::geometry::Offset;
    use flui_interaction::events::{PointerKind, make_down_event_for_id, make_move_event_for_id};
    use flui_platform::PlatformInput;

    let reached = Reached::default();
    reached.desk.set(true);
    let (run, window) = on_the_system_clock(&reached);
    let mouse = flui_interaction::ids::PointerId::try_from(1).expect("nonzero");
    let mut events = vec![
        make_down_event_for_id(mouse, Offset::new(100.0, 20.0), PointerKind::Mouse).expect("down"),
    ];
    for y in [35.0, 60.0, 61.0] {
        events.push(
            make_move_event_for_id(mouse, Offset::new(100.0, y), PointerKind::Mouse).expect("move"),
        );
    }
    let frame = || {
        flui_platform::PlatformWindow::request_redraw(&window);
        for _ in 0..8 {
            run.run_owner_turn();
        }
        std::thread::sleep(PACE);
    };
    let redrawn = || {
        let rebuild = reached.rebuild.borrow();
        let rebuild = rebuild.as_ref().expect("mounted");
        rebuild.schedule(RebuildReason::StateChange);
        frame();
    };
    for event in events {
        window.inject_event(PlatformInput::Pointer(event));
        // What the application draws serves the drag's haptic and starts the spring's time.
        redrawn();
    }
    for _ in 0..4 {
        redrawn();
    }
    let due = run
        .wake_deadline()
        .map(|due| due.saturating_duration_since(std::time::Instant::now()));
    let frames = native_loop(&run, &window, Duration::from_millis(800));
    let at_rest = reached.sprung.get();
    redrawn();
    assert_eq!(reached.sprung.get(), 1, "premise: a drawn frame springs it");
    assert_eq!(
        at_rest, 1,
        "{frames} frames in 800 ms, the first due in {due:?}"
    );
    assert!(frames < 40, "{frames} frames in 800 ms");
}
