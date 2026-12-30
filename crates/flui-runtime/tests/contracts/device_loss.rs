//! A frame dropped on a lost GPU device waits out the dropped-frame backoff,
//! and a given-up device rebuild holds the presentation's frames until the
//! application asks for a new one (ADR-0267).

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use flui_foundation::geometry::Offset;
use flui_foundation::{ManualClock, MonotonicClock};
use flui_interaction::events::{Code, make_down_event, make_scroll_event, make_up_event};
use flui_interaction::testing::input::KeyEventBuilder;
use flui_platform::PlatformInput;
use flui_platform::input::pointer::PointerKind;
use flui_runtime::frame_failure::{
    DeviceRecovery, FailureDisposition, FrameFailureHandler, FrameFailureKind,
};
use flui_runtime::sink::{FrameSink, SubmitVerdict};
use flui_runtime::ui_runtime::UiRuntime;

/// A sink whose device is lost until the test says otherwise.
struct Device {
    lost: bool,
    submits: usize,
}

impl FrameSink for Device {
    fn surface_size(&mut self) -> (u32, u32) {
        (400, 400)
    }

    fn submit(
        &mut self,
        _epoch: flui_foundation::FrameEpoch,
        _: flui_layer::ScenePublication,
    ) -> SubmitVerdict {
        self.submits += 1;
        if self.lost {
            SubmitVerdict::DeviceLost
        } else {
            SubmitVerdict::Presented
        }
    }
}

struct Lost {
    runtime: UiRuntime,
    wakes: Arc<AtomicUsize>,
    reports: Rc<RefCell<Vec<(DeviceRecovery, FailureDisposition)>>>,
    device: Device,
    clock: ManualClock,
}

impl Lost {
    /// A mounted runtime whose first frame was dropped on a lost device.
    fn new() -> Self {
        Self::showing(&flui_widgets::Text::new("lost"))
    }

    /// [`Self::new`] with `root` mounted.
    fn showing(root: &(impl flui_view::View + Clone + 'static)) -> Self {
        let wakes = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&wakes);
        let clock = ManualClock::new();
        let runtime = crate::owner_publication::runtime_with_wake_on(
            Arc::new(move || {
                count.fetch_add(1, Ordering::SeqCst);
            }),
            flui_scheduler::ClockSource::Manual(clock.clone()),
        );
        runtime.attach_root_widget(root).expect("mount the root");
        let reports = Rc::new(RefCell::new(Vec::new()));
        let seen = Rc::clone(&reports);
        runtime.set_frame_failure_handler(Some(FrameFailureHandler::new(move |report| {
            let FrameFailureKind::DeviceLost { recovery, .. } = report.kind else {
                panic!("only device loss fails here: {:?}", report.kind);
            };
            seen.borrow_mut().push((recovery, report.disposition));
        })));
        let mut lost = Self {
            runtime,
            wakes,
            reports,
            device: Device {
                lost: true,
                submits: 0,
            },
            clock,
        };
        assert!(!lost.run_frame(), "the lost device shows nothing");
        assert_eq!(lost.device.submits, 1, "the first frame reached the device");
        lost
    }

    fn run_frame(&mut self) -> bool {
        self.runtime
            .pump(&mut self.clock, &mut self.device)
            .presented()
    }

    /// Move the clock to the dropped frame's retry deadline, as a host woken at it.
    fn wait_out_the_backoff(&self) {
        let deadline = self
            .runtime
            .failure_retry_deadline()
            .expect("a dropped frame waits out its backoff");
        self.clock
            .advance(deadline.saturating_duration_since(self.clock.now()));
        assert!(self.runtime.has_pending_work(), "the frame is due again");
    }

    fn reports(&self) -> Vec<(DeviceRecovery, FailureDisposition)> {
        self.reports.borrow().clone()
    }

    /// Whether the runtime asks its host for another frame, by wake or by
    /// pending work.
    fn wants_a_frame(&self, wakes_before: usize) -> bool {
        self.wakes.load(Ordering::SeqCst) > wakes_before || self.runtime.has_pending_work()
    }
}

#[test]
fn a_frame_dropped_on_a_lost_device_waits_out_the_backoff() {
    let lost = Lost::new();
    assert_eq!(
        lost.reports(),
        vec![(DeviceRecovery::Pending, FailureDisposition::FrameDropped)],
        "the dropped frame is reported once, before any rebuild failed"
    );
    assert!(
        lost.runtime.failure_retry_deadline().is_some(),
        "the frame is tried again after the dropped-frame backoff"
    );
    assert!(
        !lost.runtime.needs_redraw(),
        "no frame is asked for before the backoff runs out"
    );
    assert!(
        !lost.runtime.has_pending_work(),
        "the repaint waits for the deadline"
    );
    assert_eq!(
        lost.runtime.next_wake(),
        lost.runtime.failure_retry_deadline(),
        "the host sleeps until the retry deadline"
    );
}

#[test]
fn a_failed_rebuild_is_reported_with_the_dropped_frame() {
    let mut lost = Lost::new();
    lost.runtime
        .note_primary_device_recovery(Some(DeviceRecovery::Failed { attempts: 3 }));
    lost.wait_out_the_backoff();
    assert!(!lost.run_frame());
    assert_eq!(
        lost.reports().last(),
        Some(&(
            DeviceRecovery::Failed { attempts: 3 },
            FailureDisposition::FrameDropped
        )),
    );
}

#[test]
fn a_given_up_rebuild_holds_frames_until_the_application_asks_again() {
    let mut lost = Lost::new();
    lost.runtime
        .note_primary_device_recovery(Some(DeviceRecovery::Abandoned { attempts: 17 }));
    assert_eq!(
        lost.reports().last(),
        Some(&(
            DeviceRecovery::Abandoned { attempts: 17 },
            FailureDisposition::FrameDropped
        )),
        "giving up is reported"
    );
    let reported = lost.reports().len();
    let wakes = lost.wakes.load(Ordering::SeqCst);
    assert_eq!(
        lost.runtime.failure_retry_deadline(),
        None,
        "no retry is waited out"
    );
    assert!(
        !lost.wants_a_frame(wakes),
        "a given-up device asks for no frame"
    );

    // A frame some other source asks for still reaches the dead device, and
    // neither reports again nor arms a retry.
    lost.runtime.wake_frame();
    assert!(!lost.run_frame());
    assert_eq!(lost.reports().len(), reported, "giving up is reported once");
    assert_eq!(lost.runtime.failure_retry_deadline(), None);
    let wakes = lost.wakes.load(Ordering::SeqCst);
    assert!(!lost.wants_a_frame(wakes));

    assert!(lost.runtime.retry_render_device(), "a rebuild is asked for");
    assert_eq!(
        lost.runtime.primary_device_recovery(),
        Some(DeviceRecovery::Pending)
    );
    assert!(
        lost.wants_a_frame(wakes),
        "the asked-for rebuild asks for a frame"
    );
    assert!(
        !lost.runtime.retry_render_device(),
        "a rebuild already asked for is not asked again"
    );

    lost.runtime.note_primary_device_recovery(None);
    lost.device.lost = false;
    let submits = lost.device.submits;
    assert!(lost.run_frame(), "the rebuilt device shows the whole tree");
    assert_eq!(lost.device.submits, submits + 1);
}

/// A dead renderer is reported once, even over a rebuild already given up,
/// its frames go on without drawing, and a rebuild the application asks for leaves
/// it as it is (ADR-0305 §9). The death asks for one frame, which commits
/// the tree a frame dropped before it left uncommitted.
///
/// Red-check: report only a change into a given-up state (drop `dies` in
/// `note_primary_device_recovery`) and the death over the given-up rebuild is never reported.
/// ```diff
/// src/ui_runtime/frame_clock.rs
/// -        if gives_up || dies {
/// +        if gives_up {
/// ```
#[test]
fn a_dead_renderer_is_reported_once_and_its_frames_go_on() {
    // The first frame was dropped on the lost device, so its tree is not
    // committed when the renderer is found dead.
    let mut lost = Lost::new();
    lost.runtime
        .note_primary_device_recovery(Some(DeviceRecovery::Abandoned { attempts: 10 }));
    let before_death = lost.wakes.load(Ordering::SeqCst);
    lost.runtime
        .note_primary_device_recovery(Some(DeviceRecovery::Dead));
    assert_eq!(
        lost.reports().last(),
        Some(&(DeviceRecovery::Dead, FailureDisposition::FrameDropped)),
        "the death is reported over the given-up rebuild"
    );
    assert!(
        lost.wakes.load(Ordering::SeqCst) > before_death,
        "the death asks for the one frame that commits the dropped frame's tree"
    );
    // The dead renderer answers it without drawing, as the host's sink does.
    lost.device.lost = false;
    let submits = lost.device.submits;
    let _shown = lost.run_frame();
    assert_eq!(lost.device.submits, submits + 1, "that frame is run");
    let reported = lost.reports().len();
    lost.runtime
        .note_primary_device_recovery(Some(DeviceRecovery::Dead));
    assert_eq!(lost.reports().len(), reported, "the death is reported once");
    let wakes = lost.wakes.load(Ordering::SeqCst);
    assert!(
        !lost.wants_a_frame(wakes),
        "a dead renderer asks for no frame while nothing changes"
    );
    assert!(
        !lost.runtime.retry_render_device(),
        "a rebuild asked for changes nothing"
    );
    assert_eq!(
        lost.runtime.primary_device_recovery(),
        Some(DeviceRecovery::Dead)
    );
    // The frames go on, answered without drawing, so input and the semantics
    // tree still follow the application.
    lost.runtime.mark_primary_needs_full_repaint();
    assert!(
        lost.runtime.has_pending_work(),
        "work asked for after the death runs a frame"
    );
    let submits = lost.device.submits;
    let _shown = lost.run_frame();
    assert_eq!(lost.device.submits, submits + 1, "that frame is run");
    assert_eq!(lost.reports().len(), reported, "and reports nothing");
}

/// A dropped frame's paced retry is due work at its backoff deadline, never
/// tree work a runner may pace behind a frame that showed nothing
/// (ADR-0353 decision 4), and a repaint asked for is tree work.
///
/// Red-check: drop the backoff from `has_pending_tree_work` and the retry shows as tree work
/// before its deadline.
/// ```diff
/// src/ui_runtime/frame_clock.rs
/// -            && presentation.failure_retry_at().is_none()
/// ```
#[test]
fn a_dropped_frames_retry_is_due_work_and_a_repaint_is_tree_work() {
    let lost = Lost::new();
    assert!(
        !lost.runtime.has_pending_tree_work(),
        "a backoff that runs leaves no tree work"
    );
    assert!(
        !lost.runtime.has_pending_due_work(),
        "nor due work before its deadline"
    );
    lost.wait_out_the_backoff();
    assert!(
        lost.runtime.has_pending_due_work(),
        "the retry is due work once the backoff is over"
    );
    assert!(
        !lost.runtime.has_pending_tree_work(),
        "and not tree work a runner would hold behind its fallback"
    );

    let runtime = crate::owner_publication::runtime_with_wake(Arc::new(|| {}));
    runtime
        .attach_root_widget(&flui_widgets::Text::new("tree"))
        .expect("mount the root");
    runtime.mark_primary_needs_full_repaint();
    assert!(
        runtime.has_pending_tree_work(),
        "a repaint asked for is tree work"
    );
    assert!(!runtime.has_pending_due_work(), "and nothing is due");
}

/// A pointer move is input work: the frame that delivers it is the one a
/// runner paces behind any pending fallback, and it is neither tree work that
/// would make a later fallback hold the tree nor due work with an instant of
/// its own (ADR-0353 decision 4).
///
/// Red-check: count pending motion as tree work and the move shows as tree work.
/// ```diff
/// src/ui_runtime/frame_clock.rs
/// -                || presentation.owes_publication())
/// +                || presentation.owes_publication()
/// +                || presentation.gestures().has_pending_motion())
/// ```
#[test]
fn a_pointer_move_is_input_work_and_neither_tree_nor_due_work() {
    let mut lost = Lost::new();
    lost.device.lost = false;
    lost.wait_out_the_backoff();
    assert!(lost.run_frame(), "the retried frame presents");
    assert!(
        !lost.runtime.has_pending_work(),
        "a presented frame leaves nothing pending"
    );
    let at = flui_foundation::geometry::Offset::new(5.0, 5.0);
    let touch = flui_platform::input::pointer::PointerKind::Touch;
    for event in [
        flui_interaction::events::make_down_event(at, touch).expect("finite touch"),
        flui_interaction::events::make_move_event(
            flui_foundation::geometry::Offset::new(9.0, 9.0),
            touch,
        )
        .expect("finite touch"),
    ] {
        lost.runtime.enter(|runtime| {
            runtime.handle_input_addressed(
                runtime.presentation_id(),
                flui_platform::PlatformInput::Pointer(event),
            );
        });
    }
    assert!(
        lost.runtime.has_pending_input_work(),
        "the move waits for the frame that delivers it"
    );
    assert!(
        !lost.runtime.has_pending_tree_work(),
        "and is not tree work"
    );
    assert!(!lost.runtime.has_pending_due_work(), "nor due work");
}

/// A window whose GPU device is given up and that counts what its button hears.
struct Frozen {
    lost: Lost,
    taps: Rc<Cell<usize>>,
    cancels: Rc<Cell<usize>>,
    signals: Rc<Cell<usize>>,
    keys: Rc<Cell<usize>>,
}

impl Frozen {
    /// A window that shows its button on a device that still renders.
    fn shown() -> Self {
        let [taps, cancels, signals, keys] = std::array::from_fn(|_| Rc::new(Cell::new(0)));
        let count = |counter: &Rc<Cell<usize>>| {
            let counter = Rc::clone(counter);
            move || counter.set(counter.get() + 1)
        };
        let [tapped, cancelled, signalled, pressed] = [&taps, &cancels, &signals, &keys].map(count);
        let button = flui_widgets::Listener::new()
            .on_pointer_cancel(move |_, _| cancelled())
            .on_pointer_signal(move |_, _| signalled())
            .child(
                flui_widgets::GestureDetector::new()
                    .on_tap(move |_| tapped())
                    .child(flui_widgets::ColoredBox::new(
                        flui_painting::styling::Color::RED,
                    )),
            );
        let mut lost = Lost::showing(
            &flui_widgets::Focus::new(button)
                .autofocus(true)
                .on_key_event(move |_, _| {
                    pressed();
                    flui_interaction::focus::KeyEventResult::Handled
                }),
        );
        lost.device.lost = false;
        lost.wait_out_the_backoff();
        assert!(lost.run_frame(), "the button is on screen");
        Self {
            lost,
            taps,
            cancels,
            signals,
            keys,
        }
    }

    fn give_up(&self) {
        self.lost
            .runtime
            .note_primary_device_recovery(Some(DeviceRecovery::Abandoned { attempts: 3 }));
    }

    /// The device is back, and the window drawn.
    fn return_the_device(&mut self) {
        self.lost.runtime.note_primary_device_recovery(None);
        assert!(self.lost.run_frame(), "the next device shows the window");
        self.lost.run_frame();
    }

    fn send(&self, input: PlatformInput) {
        self.lost.runtime.enter(|runtime| {
            runtime.handle_input_addressed(runtime.presentation_id(), input);
        });
    }

    fn down(&self) {
        self.send(PlatformInput::Pointer(
            make_down_event(AT, PointerKind::Touch).expect("finite touch"),
        ));
    }

    fn up(&self) {
        self.send(PlatformInput::Pointer(
            make_up_event(AT, PointerKind::Touch).expect("finite touch"),
        ));
    }
}

/// On the button.
const AT: Offset<f64> = Offset::new(5.0, 5.0);

/// A press on a frozen picture is an act its host hears of once, for which a frame is asked, and
/// nothing else: no tap comes of it, then or once the device is back, also when the contact ends
/// after the return, and also while a device the application asked for is awaited. The next press
/// taps (ADR-0602 §4).
///
/// Red-check: hold the press as an uncommitted window's and ten taps on a dead screen are ten
/// taps on the next picture.
/// ```diff
/// src/ui_runtime/input.rs
/// -        if pointer && presentation.picture_is_frozen() {
/// +        if false {
/// ```
#[test]
fn a_press_on_a_frozen_picture_asks_for_a_device_and_taps_nothing() {
    for asked in [false, true] {
        let mut window = Frozen::shown();
        assert!(!window.lost.runtime.take_primary_user_act());
        window.give_up();
        if asked {
            assert!(window.lost.runtime.retry_render_device());
        }
        let wakes = window.lost.wakes.load(Ordering::SeqCst);
        window.down();
        assert!(window.lost.wakes.load(Ordering::SeqCst) > wakes);
        assert!(window.lost.runtime.take_primary_user_act());
        assert!(!window.lost.runtime.take_primary_user_act(), "told once");
        window.up();
        assert!(!window.lost.runtime.take_primary_user_act(), "one act");
        window.send(PlatformInput::Pointer(
            make_scroll_event(AT, Offset::new(0.0, 20.0)).expect("finite scroll"),
        ));
        window.down();
        window.return_the_device();
        window.up();
        assert_eq!(window.taps.get(), 0, "asked: {asked}");
        assert_eq!(window.signals.get(), 0, "asked: {asked}");

        window.down();
        window.up();
        assert_eq!(window.taps.get(), 1, "asked: {asked}");
    }
}

/// A contact under way when the device is given up ends with a cancel, and a release that comes
/// after the return is no tap.
#[test]
fn a_contact_under_way_is_cancelled_when_the_device_is_given_up() {
    let mut window = Frozen::shown();
    window.down();
    window.give_up();
    assert_eq!(window.cancels.get(), 1);
    window.return_the_device();
    window.up();
    assert_eq!(window.taps.get(), 0);
    assert_eq!(window.cancels.get(), 1);
}

/// Keys follow the focus and not the picture, so a frozen window still hears them; one is an act.
#[test]
fn a_key_reaches_a_window_without_a_device() {
    let window = Frozen::shown();
    window.give_up();
    window.send(PlatformInput::Keyboard(
        KeyEventBuilder::new(Code::KeyA).build(),
    ));
    assert_eq!(window.keys.get(), 1);
    assert!(window.lost.runtime.take_primary_user_act());
}
