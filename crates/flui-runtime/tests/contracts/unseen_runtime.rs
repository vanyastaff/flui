//! Who serves a runtime no window of which is seen (ADR-0507): its host's turn
//! of the owner, asked for by the runtime itself, and a frame again once a
//! window is seen.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::task::{Poll, Waker};

use flui_foundation::ManualClock;
use flui_foundation::sync::CrossThreadMutex;
use flui_platform::PlatformWindow;
use flui_runtime::presentation::PresentationWindow;
use flui_runtime::sink::{FrameSink, SubmitVerdict};
use flui_runtime::ui_runtime::{RuntimeHostServices, UiRuntime};
use flui_scheduler::TaskToken;
use flui_testing::host::HeadlessWindow;

/// A sink that shows every frame.
struct Shown;

impl FrameSink for Shown {
    fn surface_size(&mut self) -> (u32, u32) {
        (40, 40)
    }

    fn submit(
        &mut self,
        _epoch: flui_foundation::FrameEpoch,
        _: flui_layer::ScenePublication,
    ) -> SubmitVerdict {
        SubmitVerdict::Presented
    }
}

/// A runtime at rest, whose host counts what it is asked for and gives nothing
/// by itself.
pub(crate) struct Hosted {
    pub(crate) runtime: UiRuntime,
    pub(crate) clock: ManualClock,
    frames: Arc<AtomicUsize>,
    turns: Arc<AtomicUsize>,
}

impl Hosted {
    pub(crate) fn new() -> Self {
        let clock = ManualClock::new();
        let redraw = Arc::new(AtomicBool::new(false));
        let frames = Arc::new(AtomicUsize::new(0));
        let turns = Arc::new(AtomicUsize::new(0));
        let (wanted, asked) = (Arc::clone(&redraw), Arc::clone(&frames));
        let turned = Arc::clone(&turns);
        let fonts = flui_painting::FontCollection::new();
        let services = RuntimeHostServices::new(
            Arc::new(move || {
                wanted.store(true, Ordering::Release);
                asked.fetch_add(1, Ordering::SeqCst);
            }),
            redraw,
            &fonts,
            flui_scheduler::ClockSource::Manual(clock.clone()),
        )
        .with_owner_turn(Arc::new(move || {
            turned.fetch_add(1, Ordering::SeqCst);
        }));
        let window: Rc<dyn PlatformWindow> = Rc::new(HeadlessWindow::new(40, 40));
        let mut runtime = UiRuntime::try_new(PresentationWindow::new(window, None), 1.0, services)
            .expect("a manual-clock runtime");
        runtime
            .attach_root_widget(&flui_widgets::SizedBox::square(10.0))
            .expect("the root mounts");
        for _ in 0..4 {
            let _ = runtime.pump(&mut clock.clone(), &mut Shown);
        }
        assert!(!runtime.needs_redraw(), "a still root rests");
        Self {
            runtime,
            clock,
            frames,
            turns,
        }
    }

    /// What the host was asked for since the last question: frames, and turns
    /// without one.
    fn asked(&self) -> (usize, usize) {
        (
            self.frames.swap(0, Ordering::SeqCst),
            self.turns.swap(0, Ordering::SeqCst),
        )
    }

    fn seen(&self, seen: bool) {
        self.runtime
            .update_window_visibility(self.runtime.presentation_id(), seen);
    }

    pub(crate) fn frame(&mut self) {
        let _ = self.runtime.pump(&mut self.clock.clone(), &mut Shown);
    }

    /// A task that waits, and what another thread has to say to it.
    fn waiting_task(&mut self) -> (TaskToken, Arc<CrossThreadMutex<Mail>>, Rc<Cell<bool>>) {
        let mail = Arc::new(CrossThreadMutex::new(Mail::default()));
        let done = Rc::new(Cell::new(false));
        let (reader, finished) = (Arc::clone(&mail), Rc::clone(&done));
        let task = self
            .runtime
            .owner_frame()
            .async_driver()
            .spawn_local(Box::pin(std::future::poll_fn(move |cx| {
                let mut mail = reader.lock();
                if mail.sent {
                    finished.set(true);
                    return Poll::Ready(());
                }
                mail.waker = Some(cx.waker().clone());
                Poll::Pending
            })));
        self.frame();
        (task, mail, done)
    }
}

/// What a thread hands to a task of the runtime.
#[derive(Default)]
struct Mail {
    sent: bool,
    waker: Option<Waker>,
}

fn send(mail: &CrossThreadMutex<Mail>) {
    let waker = {
        let mut mail = mail.lock();
        mail.sent = true;
        mail.waker.take()
    };
    waker.expect("the task waits").wake();
}

/// A wake asks for a frame alone while frames run, and for a turn of the owner
/// too while they do not. The turn runs the task, with no frame.
///
/// Red-check: ask for the frame alone at every wake.
/// ```diff
/// src/runtime_services.rs
/// -        if !frames.frames_run() {
/// +        if false {
/// ```
#[test]
fn a_wake_asks_for_the_owners_turn_while_no_frame_runs() {
    let mut host = Hosted::new();
    let (_seen, mail, done) = host.waiting_task();
    host.asked();
    send(&mail);
    assert_eq!(host.asked(), (1, 0), "a frame serves a window that is seen");
    host.frame();
    assert!(done.get());

    let (_unseen, mail, done) = host.waiting_task();
    host.seen(false);
    host.runtime.pump_background();
    host.asked();
    send(&mail);
    let (_, turns) = host.asked();
    assert_eq!(turns, 1);
    host.runtime.pump_background();
    assert!(done.get());
}

/// The frames going off ask for a turn: the frame that queued work waits for
/// may not come.
///
/// Red-check: ask for a turn at a wake alone.
/// ```diff
/// src/ui_runtime/presentation_lifecycle.rs
/// -        self.frame_wait.start_over();
/// -        if let Some(owner_turn) = &self.owner_turn {
/// -            owner_turn();
/// -        }
/// +        self.frame_wait.start_over();
/// ```
#[test]
fn the_owners_turn_takes_over_what_waits_for_a_frame() {
    let mut host = Hosted::new();
    let (_task, mail, done) = host.waiting_task();
    send(&mail);
    host.asked();
    host.seen(false);
    assert_eq!(host.asked().1, 1);
    host.runtime.pump_background();
    assert!(done.get());
}

/// A window system may give an unseen window the frame a wake asked for, which
/// then runs nothing, and the window may be seen again before the owner's
/// turn. The frames coming back ask for another one.
///
/// Red-check: leave the woken task to the turn that was asked for, which a host does not give a
/// runtime that runs frames.
/// ```diff
/// /crates/flui-scheduler/src/scheduler.rs
/// -                !frames_were_enabled && should_render,
/// +                false,
/// ```
#[test]
fn a_frame_takes_over_what_waits_for_the_owners_turn() {
    let mut host = Hosted::new();
    let (_task, mail, done) = host.waiting_task();
    host.seen(false);
    host.runtime.pump_background();
    send(&mail);
    host.asked();
    host.seen(true);
    assert_eq!(host.asked().0, 1, "the task waits for a frame again");
    host.frame();
    assert!(done.get());
}

/// A window seen again asks for one frame, whether or not something waited for
/// it. With nothing to do that one shows nothing: the window system has the
/// last one still (ADR-0304).
///
/// Red-check: ask for the frame beside the scheduler, which asks for it too.
/// ```diff
/// src/ui_runtime/presentation_lifecycle.rs
/// -                    if presentation.has_frame_work() {
/// +                    if true {
/// ```
#[test]
fn a_runtime_at_rest_asks_for_one_frame_as_it_is_seen_again() {
    let mut host = Hosted::new();
    host.seen(false);
    host.runtime.pump_background();
    host.asked();
    host.seen(true);
    assert_eq!(host.asked().0, 1);
}

/// What waits for a frame's end waits on while the frames do not come. A turn
/// without one asks for none, or each would bring the next, and the first frame
/// given again asks for the one that ends the wait.
///
/// Red-check: ask again for whoever waits while the frames are withheld.
/// ```diff
/// /crates/flui-scheduler/src/scheduler.rs
/// -        if self.inner.wake.frames_run()
/// -            && self
/// +        if self.inner.wake.frames_enabled.load(Ordering::SeqCst)
/// +            && self
/// ```
/// Red-check: ask for nothing as a frame is given.
/// ```diff
/// /crates/flui-scheduler/src/scheduler.rs
/// -            .swap(false, Ordering::SeqCst)
/// -        {
/// -            self.request_frame_anew();
/// +            .swap(false, Ordering::SeqCst)
/// +        {
/// ```
#[test]
fn a_wait_for_a_frame_asks_for_no_turns_while_none_comes() {
    let mut host = Hosted::new();
    let mut ended = std::pin::pin!(host.runtime.scheduler().end_of_frame());
    let mut poll = |cx: &mut std::task::Context<'_>| ended.as_mut().poll(cx).is_ready();
    let mut cx = std::task::Context::from_waker(Waker::noop());
    assert!(!poll(&mut cx));
    host.runtime.scheduler().withhold_frames();
    host.runtime.pump_background();
    host.asked();
    host.runtime.pump_background();
    assert_eq!(host.asked(), (0, 0));

    host.runtime.scheduler().frame_given();
    assert_eq!(host.asked().0, 1);
    host.frame();
    assert!(poll(&mut cx));
}
