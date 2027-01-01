//! [`HeadlessHost`]'s failure contract: a frame failure the UI runtime contains
//! is raised after the pump, the first failure of a pump stays authoritative,
//! and the UI runtime keeps producing frames once the cause is gone.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use flui_foundation::Leaf;
use flui_foundation::geometry::Size;
use flui_rendering::{
    BoxLayoutContext, PaintContext, parent_data::BoxParentData, traits::RenderBox,
};
use flui_testing::host::{HeadlessHost, HeadlessWindow};
use flui_testing::widgets::{lay_out, tight};
use flui_view::{
    AppLifecycleState, BuildContext, CloseReason, IntoView, LifecycleContext, RenderView,
    StatefulView, View, ViewState,
};

/// A 40 × 24 leaf, the root a failing frame is driven over.
#[derive(Debug)]
struct TripwireBox;

impl flui_foundation::inspect::Inspect for TripwireBox {
    fn kind(&self) -> &'static str {
        "TripwireBox"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for TripwireBox {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        _ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok(Size::new(40.0, 24.0))
    }

    fn paint(&self, _ctx: &mut PaintContext<'_, Leaf>) {}
}

#[derive(Clone)]
struct Tripwire;

impl RenderView for Tripwire {
    type Protocol = flui_rendering::protocol::BoxProtocol;
    type RenderObject = TripwireBox;

    fn create_render_object(&self, _ctx: &flui_view::RenderObjectContext<'_>) -> TripwireBox {
        TripwireBox
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        _render_object: &mut TripwireBox,
    ) -> flui_rendering::RenderUpdateImpact {
        flui_rendering::RenderUpdateImpact::NONE
    }
}

impl View for Tripwire {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}

/// A UI runtime with a tripwire root before its first frame, whose frames drop in their Scene
/// segment while the returned flag is set (`HeadlessHost::fail_frames_while`): the runtime marks
/// the window for a repaint before each retry, so every attempt drops again without a new mark.
fn tripwire_ui_runtime(armed: bool) -> (HeadlessHost, Rc<Cell<bool>>) {
    let armed = Rc::new(Cell::new(armed));
    let ui_runtime = HeadlessHost::new(HeadlessWindow::new(40, 24));
    ui_runtime
        .attach(&Tripwire)
        .expect("a fresh ui_runtime has no root yet");
    ui_runtime.fail_frames_while(ui_runtime.primary_window(), Rc::clone(&armed));
    (ui_runtime, armed)
}

fn panic_text(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
        .unwrap_or_default()
}

/// A Scene-segment panic the UI runtime contains as a dropped frame is raised after the
/// pump, with the runtime's report.
///
/// Fails against a driver that returns the pump's outcome as is: the UI runtime
/// contains the panic, the pump returns normally and nothing is raised.
#[test]
fn a_contained_frame_failure_is_raised_after_the_pump() {
    let (mut ui_runtime, _armed) = tripwire_ui_runtime(true);

    let raised = flui_foundation::panic::catch(|| ui_runtime.pump(Duration::ZERO))
        .expect_err("the contained frame failure must be raised");

    let text = panic_text(raised.payload());
    assert!(
        text.contains("frame segment panicked in Scene"),
        "the raised panic carries the ui_runtime's segment report, got {text:?}"
    );
    assert_eq!(
        ui_runtime.sink().submits(),
        0,
        "a dropped frame submits nothing"
    );
}

/// Once the cause is gone, the pump at the retry deadline paints: the raise left the UI runtime
/// able to make progress, and the failure is not raised again.
///
/// Fails against a driver that keeps a raised report and raises it on every
/// later pump, or that leaves the UI runtime unable to frame after the raise.
#[test]
fn the_ui_runtime_makes_progress_after_a_raised_failure() {
    let (mut ui_runtime, armed) = tripwire_ui_runtime(true);
    let _ = flui_foundation::panic::catch(|| ui_runtime.pump(Duration::ZERO))
        .expect_err("the armed tripwire fails the first frame");

    armed.set(false);
    let outcome = ui_runtime
        .pump_next_frame()
        .expect("the dropped frame armed its retry");

    assert!(outcome.presented(), "the retried frame presents");
    assert_eq!(ui_runtime.sink().submits(), 1);
    assert!(
        ui_runtime.sink().layer_tree().is_some(),
        "the sink keeps the scene the retried frame composited"
    );
}

/// Schedule a post-frame callback that panics, through the UI runtime's own
/// owner-local lane.
fn schedule_post_frame_panic(ui_runtime: &HeadlessHost) {
    ui_runtime
        .post_frame_handle()
        .schedule(|_timing| panic!("post-frame callback panicked"))
        .expect("the ui_runtime's post-frame lane is alive");
}

/// After a pump that unwound, the next pump runs: it returns, and the
/// post-frame lane the unwind went through still runs a callback. A frame is
/// requested first, so the frame latch the unwind left behind must let it
/// through.
fn assert_progress_after_unwind(ui_runtime: &mut HeadlessHost) -> flui_runtime::pump::FrameOutcome {
    let ran = Arc::new(AtomicBool::new(false));
    let ran_in_callback = Arc::clone(&ran);
    ui_runtime
        .post_frame_handle()
        .schedule(move |_timing| ran_in_callback.store(true, Ordering::SeqCst))
        .expect("the post-frame lane survives the unwind");
    ui_runtime.request_frame();

    let outcome = ui_runtime.pump(Duration::ZERO);

    assert!(
        ran.load(Ordering::SeqCst),
        "the frame after the unwind runs its post-frame callbacks"
    );
    outcome
}

/// An incomplete presentation retains its completion callbacks. Repair makes
/// them eligible; their later failure belongs to that repaired pump, and does
/// not replay the original frame failure or prevent subsequent completion.
#[test]
fn an_incomplete_frame_retains_callbacks_until_repair_and_recovers_after_their_unwind() {
    let (mut ui_runtime, armed) = tripwire_ui_runtime(true);
    let invocations = Arc::new(AtomicUsize::new(0));
    let called = Arc::clone(&invocations);
    ui_runtime
        .post_frame_handle()
        .schedule(move |_timing| {
            called.fetch_add(1, Ordering::SeqCst);
            panic!("post-frame callback panicked");
        })
        .expect("the presentation's completion lane is alive");

    let raised = flui_foundation::panic::catch(|| ui_runtime.pump(Duration::ZERO))
        .expect_err("the incomplete pump raises its frame failure");

    let text = panic_text(raised.payload());
    assert!(
        text.contains("frame segment panicked in Scene"),
        "the incomplete pump's failure is raised, got {text:?}"
    );
    assert!(
        !text.contains("post-frame callback panicked"),
        "an incomplete presentation does not run completion callbacks, got {text:?}"
    );
    assert_eq!(invocations.load(Ordering::SeqCst), 0);
    assert_eq!(ui_runtime.sink().submits(), 0);

    armed.set(false);
    let raised = flui_foundation::panic::catch(|| ui_runtime.pump_next_frame())
        .expect_err("repair delivers the retained callback's own failure");
    assert_eq!(panic_text(raised.payload()), "post-frame callback panicked");
    assert_eq!(invocations.load(Ordering::SeqCst), 1);
    assert_eq!(ui_runtime.sink().submits(), 1);
    let _ = assert_progress_after_unwind(&mut ui_runtime);
    assert_eq!(invocations.load(Ordering::SeqCst), 1);
}

/// With nothing contained, a panic that unwinds out of the pump is raised as
/// itself, and the UI runtime frames again afterwards: the unwind left its frame
/// latch and post-frame lane usable.
///
/// Fails against a driver that swallows an unwind it has no report for.
#[test]
fn an_uncontained_unwind_is_raised_as_itself() {
    let (mut ui_runtime, _armed) = tripwire_ui_runtime(false);
    let _ = ui_runtime.pump(Duration::ZERO);
    schedule_post_frame_panic(&ui_runtime);
    ui_runtime.request_frame();

    let raised = flui_foundation::panic::catch(|| ui_runtime.pump(Duration::ZERO))
        .expect_err("the post-frame panic unwinds out of the pump");

    assert_eq!(panic_text(raised.payload()), "post-frame callback panicked");
    let _outcome = assert_progress_after_unwind(&mut ui_runtime);
}

/// Counts the Detached deliveries its window makes, and asks its window to
/// close again from inside the first one, through the window's handle, as an
/// application closing its window from a lifecycle observer does.
#[derive(Clone)]
struct ClosesAgainOnDetach {
    detached: Rc<Cell<usize>>,
    /// What each close asked from inside the observer was answered.
    asked: Rc<RefCell<Vec<Result<(), flui_view::WindowClosed>>>>,
}

/// Born subscribed: the subscription lives as long as the state.
struct ClosesAgainOnDetachState {
    _observation: flui_view::LifecycleSubscription,
}

impl StatefulView for ClosesAgainOnDetach {
    type State = ClosesAgainOnDetachState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let ClosesAgainOnDetach { detached, asked } = self.clone();
        let handle = ctx.window().expect("a hosted window has a handle");
        let (_, observation) = ctx
            .lifecycle_handle()
            .expect("a ui_runtime presentation has a lifecycle")
            .subscribe(move |state| {
                if state == AppLifecycleState::Detached {
                    detached.set(detached.get() + 1);
                    asked.borrow_mut().push(handle.request_close());
                }
            })
            .expect("the presentation is open");
        ClosesAgainOnDetachState {
            _observation: observation,
        }
    }
}

impl View for ClosesAgainOnDetach {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateful(self)
    }
}

impl ViewState<ClosesAgainOnDetach> for ClosesAgainOnDetachState {
    fn build(&self, _view: &ClosesAgainOnDetach, _ctx: &dyn BuildContext) -> impl IntoView {
        flui_widgets::SizedBox::new(10.0, 10.0)
    }
}

/// One close is delivered once: a close the window asks for again from
/// inside its Detached observer reaches the host and closes nothing more,
/// the turn after carries nothing out, and the close the UI runtime repeats
/// as it retires delivers nothing a second time.
///
/// Fails against a host that carries out the ask the observer makes while
/// its window closes: the retired host's next turn panics reaching the UI
/// runtime it dropped.
#[test]
fn close_delivery_is_idempotent() {
    let detached = Rc::new(Cell::new(0));
    let asked = Rc::new(RefCell::new(Vec::new()));
    let mut host = HeadlessHost::new(HeadlessWindow::new(10, 10));
    host.attach(&ClosesAgainOnDetach {
        detached: Rc::clone(&detached),
        asked: Rc::clone(&asked),
    })
    .expect("a fresh host has no root");
    let _ = host.pump(Duration::ZERO);
    let primary = host.primary_window();

    assert!(host.request_close(primary, CloseReason::User));
    assert_eq!(
        asked.borrow().len(),
        1,
        "the observer asked for the close again"
    );
    assert!(
        !host.request_close(primary, CloseReason::Program),
        "a closed window closes no more"
    );
    let _ = host.pump(Duration::ZERO);
    drop(host);
    assert_eq!(
        detached.get(),
        1,
        "the presentation is told it is detached exactly once"
    );
}

/// A close a widget asks for through its window's handle is carried out at
/// the host's next turn, as a runner's window queue carries it out: the
/// window's guard is asked first, and a hold keeps the window open.
///
/// Fails against a host that only counts the request: the window stays open.
#[test]
fn a_close_a_widget_asks_for_is_carried_out_at_the_next_turn() {
    let handle = Rc::new(RefCell::new(None));
    let mut host = HeadlessHost::new(HeadlessWindow::new(10, 10));
    let second = host.open_window(HeadlessWindow::new(10, 10));
    host.attach_to(
        second,
        &TakesHandle {
            handle: Rc::clone(&handle),
        },
    )
    .expect("a fresh window has no root");
    let _ = host.pump(Duration::ZERO);
    let window = handle.borrow().clone().expect("init_state took the handle");

    window.request_close().expect("the window is open");
    assert!(!host.is_closed(second), "the close waits for the next turn");
    let _ = host.pump(Duration::ZERO);
    assert!(
        host.is_closed(second),
        "the next turn carried the close out"
    );
    assert_eq!(host.window_of(host.primary_window()).close_requests(), 0);
    assert_eq!(
        window.request_close(),
        Err(flui_view::WindowClosed),
        "a closed window's handle answers that it closed"
    );
}

/// The app a host stands in for is its primary window: a panic of the turn that closes it is raised
/// though another window stays open, and a panic of another window's end is not.
#[test]
fn a_primary_window_that_breaks_as_it_goes_is_told_past_the_windows_left() {
    let handles = [(); 2].map(|()| Rc::new(RefCell::new(None)));
    let breaks = |of: usize| BreaksAsItGoes {
        handle: Rc::clone(&handles[of]),
    };
    let mut host = HeadlessHost::new(HeadlessWindow::new(10, 10));
    host.attach(&breaks(0)).expect("primary root");
    let second = host.open_window(HeadlessWindow::new(10, 10));
    host.attach_to(second, &breaks(1))
        .expect("a fresh window has no root");
    let _third = host.open_window(HeadlessWindow::new(10, 10));
    let _ = host.pump(Duration::ZERO);

    let mut breaks_as_it_closes = |of: usize| {
        let handle = handles[of].borrow().clone().expect("the view was built");
        handle.request_close().expect("the window is open");
        let turn = || {
            let _ = host.pump_past_failures(Duration::ZERO);
        };
        flui_foundation::panic::catch(turn).is_err()
    };
    assert!(
        !breaks_as_it_closes(1),
        "the app goes on without its second"
    );
    assert!(breaks_as_it_closes(0), "the app ends with its window");
}

/// Panics as its window closes.
#[derive(Clone)]
struct BreaksAsItGoes {
    handle: Rc<RefCell<Option<flui_view::WindowHandle>>>,
}

struct GoingState;

impl StatefulView for BreaksAsItGoes {
    type State = GoingState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        *self.handle.borrow_mut() = ctx.window();
        GoingState
    }
}

impl View for BreaksAsItGoes {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateful(self)
    }
}

impl ViewState<BreaksAsItGoes> for GoingState {
    fn build(&self, _view: &BreaksAsItGoes, _ctx: &dyn BuildContext) -> impl IntoView {
        flui_widgets::SizedBox::new(10.0, 10.0)
    }

    fn dispose(&mut self) {
        panic!("it would not go");
    }
}

/// Keeps its window's handle.
#[derive(Clone)]
struct TakesHandle {
    handle: Rc<RefCell<Option<flui_view::WindowHandle>>>,
}

/// Holds no state of its own.
struct TakesHandleState;

impl StatefulView for TakesHandle {
    type State = TakesHandleState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        self.handle.replace(ctx.window());
        TakesHandleState
    }
}

impl View for TakesHandle {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateful(self)
    }
}

impl ViewState<TakesHandle> for TakesHandleState {
    fn build(&self, _view: &TakesHandle, _ctx: &dyn BuildContext) -> impl IntoView {
        flui_widgets::SizedBox::new(10.0, 10.0)
    }
}

/// A window opened after another closed gets an id no window of the host
/// had, so what a recording or a late event names never reaches it in place
/// of the closed one.
#[test]
fn a_window_opened_after_another_closed_has_an_id_of_its_own() {
    use flui_platform::PlatformWindow as _;

    let mut host = HeadlessHost::new(HeadlessWindow::new(100, 100));
    let first = host.open_window(HeadlessWindow::new(100, 100));
    let second = host.open_window(HeadlessWindow::new(100, 100));
    let mut seen = vec![
        host.window().id(),
        host.window_of(first).id(),
        host.window_of(second).id(),
    ];
    assert!(
        host.request_close(first, CloseReason::Program),
        "the first secondary closes"
    );
    let third = host.open_window(HeadlessWindow::new(100, 100));
    let reopened = host.window_of(third).id();
    assert!(
        !seen.contains(&reopened),
        "{reopened:?} is an id another window had: {seen:?}"
    );
    seen.push(reopened);
    let distinct: rustc_hash::FxHashSet<_> = seen.iter().collect();
    assert_eq!(
        distinct.len(),
        seen.len(),
        "every window has an id of its own: {seen:?}"
    );
}

#[test]
fn secondary_window_preserves_its_text_store_backend() {
    let mut host = HeadlessHost::new(HeadlessWindow::new(100, 100));
    let enabled = host.open_window(HeadlessWindow::new(100, 100).with_text_store_host());
    let absent = host.open_window(HeadlessWindow::new(100, 100));
    assert!(host.text_store_host_on(host.primary_window()).is_none());
    let node = flui_interaction::focus::FocusNode::new();
    host.attach_to(
        enabled,
        &flui_widgets::EditableText::new(flui_widgets::TextEditingController::new(), node.clone()),
    )
    .expect("secondary root");
    let _ = host.pump(Duration::ZERO);
    let _ = node.request_focus();
    let _ = host.pump(Duration::ZERO);
    assert!(
        host.text_store_host_on(enabled)
            .expect("backend")
            .focused_store()
            .is_some(),
        "the secondary field reaches the pull host"
    );
    assert!(host.text_store_host_on(absent).is_none());
}

/// Registers a texture when mounted and shows it; the test feeds it through
/// the shared registration.
#[derive(Clone)]
struct VideoSurface {
    shared: Rc<RefCell<Option<flui_layer::TextureRegistration>>>,
}

struct VideoSurfaceState {
    shared: Rc<RefCell<Option<flui_layer::TextureRegistration>>>,
    id: Option<flui_painting::paint::TextureId>,
}

impl View for VideoSurface {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateful(self)
    }
}

impl StatefulView for VideoSurface {
    type State = VideoSurfaceState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        VideoSurfaceState {
            shared: Rc::clone(&self.shared),
            id: None,
        }
    }
}

impl ViewState<VideoSurface> for VideoSurfaceState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        let registration = ctx
            .texture_registry()
            .expect("a window offers external textures")
            .register()
            .expect("a texture id");
        self.id = Some(registration.id());
        *self.shared.borrow_mut() = Some(registration);
    }

    fn build(&self, _view: &VideoSurface, _ctx: &dyn BuildContext) -> impl IntoView {
        flui_widgets::Texture::new(self.id.expect("registered in init_state"))
    }
}

/// Each window's texture frames ride the frames its own scene publishes, as
/// each window's ride its raster host: a frame fed to a secondary window is
/// taken by that window's publication, and the primary's stays pending.
#[test]
fn each_window_takes_its_own_texture_frames() {
    let mut host = HeadlessHost::new(HeadlessWindow::new(100, 100));
    let primary = VideoSurface {
        shared: Rc::default(),
    };
    let secondary = VideoSurface {
        shared: Rc::default(),
    };
    host.attach(&primary).expect("primary root");
    let window = host.open_window(HeadlessWindow::new(100, 100));
    host.attach_to(window, &secondary).expect("secondary root");
    let _ = host.pump(Duration::ZERO);
    let _ = host.pump(Duration::ZERO);

    let frame =
        |shade: u8| flui_painting::paint::Image::from_rgba8(1, 1, vec![shade, shade, shade, 255]);
    let secondary_id = {
        let registration = secondary.shared.borrow();
        let registration = registration.as_ref().expect("registered");
        registration.submit_frame(frame(5));
        registration.id()
    };
    let submits = host.sink().submits();
    let _ = host.pump(Duration::ZERO);
    assert_eq!(
        host.sink().submits(),
        submits + 1,
        "the texture frame is published"
    );
    let taken: Vec<_> = host
        .sink()
        .textures()
        .frames
        .iter()
        .map(|(id, image)| {
            let pixels = image.content().pixel_bytes().expect("a frame is pixels");
            (*id, pixels[0])
        })
        .collect();
    assert_eq!(
        taken,
        [(secondary_id, 5)],
        "the secondary's frame rides its publication"
    );
    let _ = host.pump(Duration::ZERO);
    assert_eq!(
        host.sink().submits(),
        submits + 1,
        "and nothing stays owed for it"
    );
}

/// A headless test's gestures follow the preset it names, never the machine
/// that runs it: a 9 px drift exceeds Android's 8 dp touch slop and stays
/// within iOS's 10 pt and the platform-neutral 18 px.
#[test]
fn gestures_follow_the_named_preset_on_every_host() {
    use flui_foundation::geometry::Offset;
    use flui_interaction::{
        events::PointerKind,
        gesture::GestureSettings,
        testing::input::{pointer_down, pointer_move, pointer_up},
    };
    use flui_platform::{PlatformInput, TargetPlatform};

    for (preset, taps) in [
        (Some(TargetPlatform::Android), 0),
        (Some(TargetPlatform::iOS), 1),
        (None, 1),
    ] {
        let mut window = HeadlessWindow::new(200, 200);
        if let Some(platform) = preset {
            window =
                window.with_gesture_preset(GestureSettings::preset(platform, PointerKind::Touch));
        }
        let mut host = HeadlessHost::new(window);
        let count = Rc::new(Cell::new(0));
        let output = Rc::clone(&count);
        host.attach(
            &flui_widgets::GestureDetector::new()
                .on_tap(move |_| output.set(output.get() + 1))
                .child(flui_widgets::ColoredBox::new(
                    flui_painting::styling::Color::RED,
                )),
        )
        .expect("attach");
        let _ = host.pump(Duration::from_millis(16));
        let start = Offset::new(40.0, 40.0);
        let drifted = Offset::new(49.0, 40.0);
        for event in [
            pointer_down(start, PointerKind::Touch).expect("down"),
            pointer_move(drifted, PointerKind::Touch).expect("move"),
            pointer_up(drifted, PointerKind::Touch).expect("up"),
        ] {
            host.dispatch(PlatformInput::Pointer(event));
        }
        assert_eq!(count.get(), taps, "preset {preset:?}");
    }
}

/// One presentation, two kinds of pointer: each contact is admitted and
/// hit-tested with its own kind's preset (ADR-0212 §4), never one profile for
/// the whole window. On Windows a finger gets the coarse row (44 px minimum
/// target, 18 px slop) and a mouse the fine one (24 px, 1 px).
#[test]
fn a_mouse_and_a_touch_get_their_own_preset_and_min_target() {
    use flui_foundation::geometry::Offset;
    use flui_interaction::{
        events::{
            PointerKind, make_down_event_for_id, make_move_event_for_id, make_up_event_for_id,
        },
        gesture::GestureProfiles,
        ids::PointerId,
    };
    use flui_platform::{PlatformInput, TargetPlatform};

    let window = HeadlessWindow::new(200, 200)
        .with_gesture_preset(GestureProfiles::preset(TargetPlatform::Windows));
    let mut host = HeadlessHost::new(window);
    let count = Rc::new(Cell::new(0));
    let output = Rc::clone(&count);
    host.attach(&flui_widgets::Stack::new((
        flui_widgets::SizedBox::new(200.0, 200.0),
        flui_widgets::Positioned::new(
            flui_widgets::HitSlop::new().child(
                flui_widgets::GestureDetector::new()
                    .on_tap(move |_| output.set(output.get() + 1))
                    .child(flui_widgets::SizedBox::new(20.0, 20.0).child(
                        flui_widgets::ColoredBox::new(flui_painting::styling::Color::RED),
                    )),
            ),
        )
        .left(90.0)
        .top(90.0),
    )))
    .expect("attach");
    let _ = host.pump(Duration::from_millis(16));

    let mut next_id = 0_u64;
    let mut contact = |kind: PointerKind, down: Offset<f64>, up: Offset<f64>| -> usize {
        next_id += 1;
        let id = PointerId::try_from(next_id).expect("nonzero pointer id");
        let before = count.get();
        for event in [
            make_down_event_for_id(id, down, kind).expect("down"),
            make_move_event_for_id(id, up, kind).expect("move"),
            make_up_event_for_id(id, up, kind).expect("up"),
        ] {
            host.dispatch(PlatformInput::Pointer(event));
        }
        let _ = host.pump(Duration::from_millis(16));
        count.get() - before
    };

    // 10 px left of the 20 px target: inside a 44 px minimum target (12 px a
    // side), outside a 24 px one (2 px a side).
    let beside = Offset::new(80.0, 100.0);
    assert_eq!(
        contact(PointerKind::Touch, beside, beside),
        1,
        "touch min target"
    );
    assert_eq!(
        contact(PointerKind::Mouse, beside, beside),
        0,
        "mouse min target"
    );
    // On the target, drifting 5 px before lifting: within a finger's slop,
    // past a mouse's.
    let (on, drifted) = (Offset::new(100.0, 100.0), Offset::new(105.0, 100.0));
    assert_eq!(contact(PointerKind::Touch, on, drifted), 1, "touch slop");
    assert_eq!(contact(PointerKind::Mouse, on, drifted), 0, "mouse slop");
}

/// The headless window hands its OS what a real host would: a region whose device edges do
/// not fit in `i32` is dropped, not saturated, and one that is not finite too.
#[test]
fn the_headless_window_drops_input_regions_no_host_could_send() {
    use flui_foundation::geometry::{DevicePoint, DeviceRect, Rect};
    use flui_platform::PlatformWindow as _;
    use flui_platform::input::regions::{DeviceInputRegion, InputRegion, InputRegionKind};

    const EXCLUSION: InputRegionKind = InputRegionKind::SystemGestureExclusion;
    let window = HeadlessWindow::new(40, 24);
    let beyond_i32 = f64::from(i32::MAX) + 10.0;
    window
        .set_input_regions(&[
            InputRegion::new(EXCLUSION, Rect::from_ltrb(0.0, 0.0, beyond_i32, 4.0)),
            InputRegion::new(EXCLUSION, Rect::from_ltrb(0.0, 0.0, f64::INFINITY, 4.0)),
            InputRegion::new(EXCLUSION, Rect::from_ltrb(1.0, 2.0, 3.0, 4.0)),
        ])
        .expect("the test host takes input regions");
    assert_eq!(
        window.input_region_updates(),
        vec![vec![DeviceInputRegion::new(
            EXCLUSION,
            DeviceRect::from_min_max(DevicePoint::new(1, 2), DevicePoint::new(3, 4)),
        )]]
    );
}

/// A frame or mode a window command set leaves the host unsettled until the pump that tells
/// the UI runtime: an idle host's loop does not wait for input, and settling pumps it.
///
/// Fails against a host whose readiness reads the UI runtime's work alone, which waits for
/// input and leaves the window's subscribers on the old frame.
#[test]
fn a_window_command_keeps_the_host_unsettled_until_it_is_observed() {
    use flui_platform::{WindowCommand, WindowFrame};
    use flui_testing::window_commands::AdmitAndApply as _;

    let (mut ui_runtime, _armed) = tripwire_ui_runtime(false);
    ui_runtime
        .pump_until_settled(Duration::from_millis(16), 8)
        .expect("a still tree settles");
    assert_eq!(ui_runtime.time_to_next_frame(), None, "idle");

    ui_runtime
        .window()
        .admit_and_apply(WindowCommand::SetFrame(WindowFrame::None))
        .expect("the headless window takes every frame");
    assert_eq!(ui_runtime.time_to_next_frame(), Some(Duration::ZERO));
    let frames = ui_runtime
        .pump_until_settled(Duration::from_millis(16), 8)
        .expect("the observation settles");
    assert!(frames >= 1, "the observation is pumped");
    assert_eq!(ui_runtime.time_to_next_frame(), None, "idle again");
}

// ============================================================================
// Backing off a frame that keeps failing (R10, ADR-0258 §6)
// ============================================================================

/// A tripwire host, armed, whose window is on a display refreshing every
/// `period`.
fn tripwire_on_display(period: Duration) -> (HeadlessHost, Rc<Cell<bool>>) {
    use flui_platform::{DisplayKey, DisplayRegistry, RefreshPeriod, WindowDisplay};

    let (host, armed) = tripwire_ui_runtime(true);
    let display = WindowDisplay::new(
        DisplayRegistry::new()
            .mint(&DisplayKey::Injected(1))
            .expect("a fresh registry mints an id"),
        Some(RefreshPeriod::try_from(period).expect("a valid refresh period")),
    );
    host.set_window_display(host.primary_window(), Some(display));
    (host, armed)
}

/// Pump `host` once after `wait` and report whether the pump raised a dropped
/// frame: whether a frame was attempted and failed.
fn attempt_after(host: &mut HeadlessHost, wait: Duration) -> bool {
    flui_foundation::panic::catch(|| host.pump(wait)).is_err()
}

/// With no input, sleep until each wake the UI runtime arms and pump, as a
/// host's loop does, until `span` has passed since the first failure.
/// Returns when each dropped frame was reported, on the host's clock.
fn failures_without_input(host: &mut HeadlessHost, span: Duration) -> Vec<Duration> {
    let mut reports = Vec::new();
    if attempt_after(host, Duration::ZERO) {
        reports.push(host.clock().elapsed());
    }
    let start = host.clock().elapsed();
    for _ in 0..500 {
        if host.clock().elapsed().saturating_sub(start) >= span {
            return reports;
        }
        let wait = host
            .time_to_next_frame()
            .expect("a frame that keeps failing keeps a retry armed");
        if attempt_after(host, wait) {
            reports.push(host.clock().elapsed());
        }
    }
    panic!("the wakes stopped advancing the clock: {reports:?}");
}

/// **A frame that fails on every attempt backs off but is never given up
/// on.** One row per refresh rate (60, 120 and 240 Hz), on the host's virtual
/// clock, with no input: every interval between two reports is at least one
/// refresh period, the intervals below
/// [`FAILURE_RETRY_CAP`](flui_runtime::frame_failure::FAILURE_RETRY_CAP) never
/// shrink, every interval once the cap is reached lies in
/// `[cap, cap + period)`, and ten caps' worth of time sees at least nine
/// reports.
///
/// Fails without the backoff: the frame is retried on every wake, so the
/// interval is a single period or none.
#[test]
fn a_repeating_frame_failure_backs_off_but_keeps_retrying() {
    use flui_runtime::frame_failure::FAILURE_RETRY_CAP;

    for hz in [60_u64, 120, 240] {
        let period = Duration::from_nanos(1_000_000_000 / hz);
        let (mut host, _armed) = tripwire_on_display(period);
        let reports = failures_without_input(&mut host, FAILURE_RETRY_CAP * 16);
        let intervals: Vec<Duration> = reports
            .windows(2)
            .map(|pair| pair[1].saturating_sub(pair[0]))
            .collect();

        assert!(
            intervals.iter().all(|interval| *interval >= period),
            "{hz} Hz: an interval is shorter than one refresh period: {intervals:?}"
        );
        let capped_from = intervals
            .iter()
            .position(|interval| *interval >= FAILURE_RETRY_CAP)
            .unwrap_or_else(|| panic!("{hz} Hz: the backoff never reached its cap: {intervals:?}"));
        assert!(
            intervals[..capped_from]
                .windows(2)
                .all(|pair| pair[0] <= pair[1]),
            "{hz} Hz: an interval below the cap shrank: {intervals:?}"
        );
        assert!(
            intervals[capped_from..]
                .iter()
                .all(|interval| *interval < FAILURE_RETRY_CAP + period),
            "{hz} Hz: an interval past the cap left [cap, cap + period): {intervals:?}"
        );
        let capped_since = reports[capped_from];
        let in_ten_caps = reports
            .iter()
            .filter(|at| **at > capped_since && **at <= capped_since + FAILURE_RETRY_CAP * 10)
            .count();
        assert!(
            in_ten_caps >= 9,
            "{hz} Hz: {in_ten_caps} reports in ten caps' worth of time: {reports:?}"
        );
    }
}

/// **A single frame failure is redrawn without input.** The frame fails once,
/// its retry is armed one refresh period later, and the pump at that wake
/// paints; then nothing is left to wake for.
///
/// Fails without the retry deadline: a dropped frame leaves no wake, and a host
/// with no input never comes back to it.
#[test]
fn a_single_frame_failure_redraws_without_input() {
    use flui_runtime::ui_runtime::DEFAULT_REFRESH_PERIOD;

    let (mut host, armed) = tripwire_ui_runtime(true);
    assert!(
        attempt_after(&mut host, Duration::ZERO),
        "the armed frame fails"
    );
    armed.set(false);

    assert_eq!(
        host.time_to_next_frame(),
        Some(DEFAULT_REFRESH_PERIOD),
        "the first retry waits one refresh period"
    );
    let outcome = host
        .pump_next_frame()
        .expect("the dropped frame armed its retry");
    assert!(outcome.presented(), "the retry paints");
    assert_eq!(
        host.pump_until_settled(DEFAULT_REFRESH_PERIOD, 4),
        Ok(0),
        "nothing is left to wake for"
    );
}

/// **Pointer motion does not cut the backoff short; a press does, once.** With
/// the frame failing on every attempt, mouse moves across the window during
/// the wait attempt nothing. A button press tries at once; a second press in
/// the same wait does not.
///
/// Fails if motion or any input re-attempts the frame: a report arrives
/// before the deadline.
#[test]
fn a_pointer_move_does_not_bypass_the_backoff() {
    use flui_foundation::geometry::Offset;
    use flui_interaction::events::{
        PointerKind, make_down_event_for_id, make_move_event_for_id, make_up_event_for_id,
    };
    use flui_interaction::ids::PointerId;
    use flui_platform::PlatformInput;

    let (mut host, _armed) = tripwire_ui_runtime(true);
    assert!(
        attempt_after(&mut host, Duration::ZERO),
        "the first frame fails"
    );
    // A second failure doubles the wait, leaving room for input inside it.
    let wait = host.time_to_next_frame().expect("a retry is armed");
    assert!(attempt_after(&mut host, wait), "the retry fails");
    let wait = host.time_to_next_frame().expect("a retry is armed");
    let step = wait / 8;

    let mouse = PointerId::try_from(1).expect("nonzero pointer id");
    for x in 1..=4 {
        let at = Offset::new(f64::from(x), 10.0);
        host.dispatch(PlatformInput::Pointer(
            make_move_event_for_id(mouse, at, PointerKind::Mouse).expect("move"),
        ));
        assert!(
            !attempt_after(&mut host, step),
            "a pointer move attempted the frame inside its backoff"
        );
    }

    let press = |host: &HeadlessHost| {
        let at = Offset::new(5.0, 10.0);
        host.dispatch(PlatformInput::Pointer(
            make_down_event_for_id(mouse, at, PointerKind::Mouse).expect("down"),
        ));
        host.dispatch(PlatformInput::Pointer(
            make_up_event_for_id(mouse, at, PointerKind::Mouse).expect("up"),
        ));
    };
    press(&host);
    assert!(
        attempt_after(&mut host, Duration::ZERO),
        "a press attempts the frame at once"
    );
    press(&host);
    assert!(
        !attempt_after(&mut host, Duration::ZERO),
        "a second press in the same wait does not"
    );
}

/// **A streak far past thirty-three failures keeps the one-second cap.** The
/// doubling is bounded before the shift, so a forty-failure streak waits
/// [`FAILURE_RETRY_CAP`](flui_runtime::frame_failure::FAILURE_RETRY_CAP), not
/// an overflowed shift's wait.
///
/// Fails with an unbounded shift: `T << 32` overflows and the wait wraps.
#[test]
fn a_failure_streak_past_thirty_three_keeps_the_one_second_cap() {
    use flui_runtime::frame_failure::FAILURE_RETRY_CAP;

    let (mut host, _armed) = tripwire_ui_runtime(true);
    let mut failures = u32::from(attempt_after(&mut host, Duration::ZERO));
    for _ in 0..400 {
        if failures == 40 {
            break;
        }
        let wait = host.time_to_next_frame().expect("a retry is armed");
        if attempt_after(&mut host, wait) {
            failures += 1;
        }
    }
    assert_eq!(failures, 40, "every wake for the retry attempted the frame");
    assert_eq!(
        host.time_to_next_frame(),
        Some(FAILURE_RETRY_CAP),
        "the fortieth failure waits the cap"
    );
}

/// The window losing OS focus and gaining it back: the key it held is
/// forgotten, so the release that arrives while it is away reaches no one,
/// and the focus inside its tree is where it was when the window returns.
///
/// Fails against a host that ignores the loss (the release reaches the
/// focused node) or that drops the tree's focus with it.
#[test]
fn a_window_that_loses_focus_forgets_its_keys_and_keeps_its_focus() {
    use flui_interaction::focus::KeyEventResult;
    use flui_platform::EventTime;
    use flui_platform::input::keyboard::{Code, Key, KeyEvent, KeyPress, KeyState};

    let log = Rc::new(RefCell::new(Vec::new()));
    let keys = Rc::clone(&log);
    let mut laid = lay_out(
        flui_widgets::Focus::new(flui_widgets::SizedBox::new(40.0, 40.0))
            .autofocus(true)
            .on_key_event(move |_, event| {
                keys.borrow_mut().push((event.state, event.key.clone()));
                KeyEventResult::Handled
            }),
        tight(100.0, 100.0),
    );
    laid.pump();
    let focused = laid
        .focus_manager()
        .primary_focus()
        .expect("the autofocus node holds the focus");
    let key = |state, name: &str| {
        KeyEvent::new(
            state,
            Key::character(name),
            Code::Unidentified,
            EventTime::from_nanos(0),
        )
    };

    laid.dispatch_key(key(KeyState::Down(KeyPress::First), "a"));
    laid.set_window_focused(false);
    laid.dispatch_key(key(KeyState::Up, "a"));
    assert_eq!(
        *log.borrow(),
        [(KeyState::Down(KeyPress::First), Key::character("a"))],
        "the release of a forgotten key reaches no one"
    );

    laid.set_window_focused(true);
    let restored = laid.focus_manager().primary_focus();
    assert!(
        restored.is_some_and(|node| Rc::ptr_eq(&node, &focused)),
        "the window returns with the focus it had"
    );
    laid.dispatch_key(key(KeyState::Down(KeyPress::First), "b"));
    assert_eq!(
        log.borrow().last(),
        Some(&(KeyState::Down(KeyPress::First), Key::character("b"))),
        "keys reach the focused node again"
    );
}

/// A window opened beside the focused one takes the OS focus: the first
/// window is told the key it held was cancelled, as when it loses focus to
/// another application.
///
/// Fails when installing the window clears the first one's focus without
/// the transfer that forgets its keys.
#[test]
fn opening_a_window_cancels_the_keys_the_focused_one_held() {
    use flui_interaction::focus::{FocusNode, KeyEventResult};
    use flui_platform::input::keyboard::{Code, Key, KeyEvent, KeyPress, KeyState};
    use flui_platform::{EventTime, PlatformInput};

    let node = FocusNode::with_debug_label("held");
    let cancelled = Rc::new(RefCell::new(Vec::new()));
    let seen = Rc::clone(&cancelled);
    let _cancel = node.register_on_key_cancel(Rc::new(move |press: &KeyEvent| {
        seen.borrow_mut().push(press.key.clone());
    }));
    let mut host = HeadlessHost::new(HeadlessWindow::new(100, 100));
    host.attach(
        &flui_widgets::Focus::new(flui_widgets::SizedBox::new(40.0, 40.0))
            .focus_node(Rc::clone(&node))
            .on_key_event(|_, _| KeyEventResult::Handled),
    )
    .expect("a fresh host has no root");
    let _ = host.pump(Duration::ZERO);
    let _ = node.request_focus();
    let _ = host.pump(Duration::ZERO);
    host.dispatch(PlatformInput::Keyboard(KeyEvent::new(
        KeyState::Down(KeyPress::First),
        Key::character("a"),
        Code::KeyA,
        EventTime::from_nanos(0),
    )));
    assert!(cancelled.borrow().is_empty(), "the key is held");

    host.open_window(HeadlessWindow::new(100, 100));
    assert_eq!(
        *cancelled.borrow(),
        [Key::character("a")],
        "the first window forgot the key it held"
    );
}

/// A window that opens beside a focused one takes its focus, which cancels
/// the first window's held keys and pressed pointers. A handler of the first
/// window that panics there is the first window's failure: the new window
/// opens, and every handler still runs (ADR-0345 §2).
///
/// Fails if a sibling's failure fails the window opening: `open_window`
/// resumes the panic.
#[test]
fn a_panicking_cancel_in_the_window_losing_focus_does_not_fail_opening_another() {
    use flui_foundation::geometry::Offset;
    use flui_interaction::events::{PointerKind, make_down_event_for_id};
    use flui_interaction::focus::{FocusNode, KeyEventResult};
    use flui_interaction::ids::PointerId;
    use flui_platform::input::keyboard::{Code, Key, KeyEvent, KeyPress, KeyState};
    use flui_platform::{EventTime, PlatformInput};

    let node = FocusNode::with_debug_label("held");
    let keys = Rc::new(Cell::new(0_u32));
    let pointers = Rc::new(Cell::new(0_u32));
    let key_count = Rc::clone(&keys);
    let _cancel = node.register_on_key_cancel(Rc::new(move |_: &KeyEvent| {
        key_count.set(key_count.get() + 1);
        panic!("the key-cancel handler fails");
    }));
    let pointer_count = Rc::clone(&pointers);
    let mut host = HeadlessHost::new(HeadlessWindow::new(100, 100));
    host.attach(
        &flui_widgets::Listener::new()
            .behavior(flui_interaction::pointer::HitTestBehavior::Opaque)
            .child(
                flui_widgets::Focus::new(flui_widgets::SizedBox::new(100.0, 100.0))
                    .focus_node(Rc::clone(&node))
                    .on_key_event(|_, _| KeyEventResult::Handled),
            )
            .on_pointer_cancel(move |_, _| -> () {
                pointer_count.set(pointer_count.get() + 1);
                panic!("the pointer-cancel handler fails");
            }),
    )
    .expect("a fresh host has no root");
    let _ = host.pump(Duration::ZERO);
    let _ = node.request_focus();
    let _ = host.pump(Duration::ZERO);
    host.dispatch(PlatformInput::Keyboard(KeyEvent::new(
        KeyState::Down(KeyPress::First),
        Key::character("a"),
        Code::KeyA,
        EventTime::from_nanos(0),
    )));
    host.dispatch(PlatformInput::Pointer(
        make_down_event_for_id(
            PointerId::try_from(1).expect("nonzero pointer id"),
            Offset::new(10.0, 10.0),
            PointerKind::Touch,
        )
        .expect("down"),
    ));

    let _ = host.pump(Duration::ZERO);
    host.open_window(HeadlessWindow::new(100, 100));
    assert_eq!(keys.get(), 1, "the held key was cancelled");
    assert_eq!(pointers.get(), 1, "the pressed pointer was cancelled");
}

/// Tab moves the primary focus to the next field, and Shift+Tab back, in a
/// root attached through `HeadlessHost`, on the primary window and on a
/// secondary one: the host wraps every root in `flui_widgets::app_root`, the
/// bindings a `flui-app` runner installs, and the UI runtime installs none.
#[test]
fn tab_moves_focus_in_a_headless_host_attached_app() {
    use flui_interaction::focus::FocusNode;
    use flui_platform::input::keyboard::{
        Code, Key, KeyEvent, KeyPress, KeyState, Modifiers, NamedKey,
    };
    use flui_platform::{EventTime, PlatformInput};
    use flui_view::ViewExt as _;
    use flui_widgets::{Column, Focus, SizedBox};

    let tab = |host: &mut HeadlessHost, modifiers: Modifiers| {
        for state in [KeyState::Down(KeyPress::First), KeyState::Up] {
            host.dispatch(PlatformInput::Keyboard(
                KeyEvent::new(
                    state,
                    Key::Named(NamedKey::Tab),
                    Code::Tab,
                    EventTime::from_nanos(0),
                )
                .with_modifiers(modifiers),
            ));
        }
        let _ = host.pump(Duration::ZERO);
    };
    for on_secondary in [false, true] {
        let mut host = HeadlessHost::new(HeadlessWindow::new(100, 100));
        let first = FocusNode::with_debug_label("first");
        let second = FocusNode::with_debug_label("second");
        let field = |node: &Rc<FocusNode>| {
            Focus::new(SizedBox::new(100.0, 20.0))
                .focus_node(Rc::clone(node))
                .boxed()
        };
        let root = Column::new((field(&first), field(&second)));
        if on_secondary {
            let window = host.open_window(HeadlessWindow::new(100, 100));
            host.attach_to(window, &root)
                .expect("a fresh window has no root");
            host.focus_window(window);
        } else {
            host.attach(&root).expect("a fresh host has no root");
        }
        let _ = host.pump(Duration::ZERO);
        let _ = first.request_focus();
        let _ = host.pump(Duration::ZERO);
        assert!(first.has_primary_focus(), "the first field takes focus");

        tab(&mut host, Modifiers::NONE);
        assert!(
            second.has_primary_focus(),
            "Tab moves focus to the next field (secondary window: {on_secondary})"
        );
        tab(&mut host, Modifiers::SHIFT);
        assert!(
            first.has_primary_focus(),
            "Shift+Tab moves focus back (secondary window: {on_secondary})"
        );
    }
}

/// Closing the window that holds the OS focus moves the focus to a window
/// that survives it, as a real host does: the next key reaches the survivor's
/// tree, and the closed window is gone from the host.
///
/// Fails against a host that only stops the closed window: the focus stays
/// with it, and the key reaches nobody; and against one that takes the focus
/// from the survivor as the closed window is asked to have it.
#[test]
fn closing_the_focused_window_moves_the_focus_to_a_survivor() {
    use flui_interaction::focus::FocusNode;
    use flui_platform::input::keyboard::{
        Code, Key, KeyEvent, KeyPress, KeyState, Modifiers, NamedKey,
    };
    use flui_platform::{EventTime, PlatformInput};
    use flui_view::ViewExt as _;
    use flui_widgets::{Column, Focus, SizedBox};

    let mut host = HeadlessHost::new(HeadlessWindow::new(100, 100));
    let first = FocusNode::with_debug_label("first");
    let second = FocusNode::with_debug_label("second");
    let field = |node: &Rc<FocusNode>| {
        Focus::new(SizedBox::new(100.0, 20.0))
            .focus_node(Rc::clone(node))
            .boxed()
    };
    let survivor = host.open_window(HeadlessWindow::new(100, 100));
    host.attach_to(survivor, &Column::new((field(&first), field(&second))))
        .expect("a fresh window has no root");
    host.attach(&SizedBox::new(10.0, 10.0))
        .expect("a fresh host has no root");
    let _ = host.pump(Duration::ZERO);
    let _ = first.request_focus();
    let primary = host.primary_window();
    host.focus_window(primary);
    let _ = host.pump(Duration::ZERO);

    assert!(host.request_close(primary, CloseReason::User));
    assert!(host.is_closed(primary));
    assert!(
        !host.is_retired(),
        "a window survives, so the runtime lives"
    );
    host.focus_window(primary);
    for state in [KeyState::Down(KeyPress::First), KeyState::Up] {
        host.dispatch_to(
            survivor,
            PlatformInput::Keyboard(
                KeyEvent::new(
                    state,
                    Key::Named(NamedKey::Tab),
                    Code::Tab,
                    EventTime::from_nanos(0),
                )
                .with_modifiers(Modifiers::NONE),
            ),
        );
    }
    let _ = host.pump(Duration::ZERO);
    assert!(
        second.has_primary_focus(),
        "the survivor holds the OS focus, so Tab reaches its tree"
    );
}

/// A frame the sink leaves unshown is not presented, whatever the reason a
/// real surface gives, and the UI runtime recovers as it does on screen: a
/// surface not ready, withdrawn or lost, a lost device, a failed frame and a
/// frame the GPU refused are retried and the next frame is shown; a refused
/// surface retries nothing until the window asks for a frame again. A lost
/// device and a GPU fault are dropped frames, which the pump raises with
/// their report.
///
/// Fails against a sink that presents every frame: the unshown frame counts
/// as a submit; and against one that answers no GPU fault: the pump raises
/// nothing for it.
#[test]
fn an_unshown_frame_is_recovered_as_its_reason_says() {
    use flui_foundation::GpuFault;
    use flui_testing::host::UnshownFrame;

    // (reason, retried by itself, the dropped frame the pump raises)
    for (how, retried, dropped) in [
        (UnshownFrame::NotReady, true, None),
        (UnshownFrame::Withdrawn, true, None),
        (UnshownFrame::SurfaceLost, true, None),
        (UnshownFrame::DeviceLost, true, Some("DeviceLost")),
        (UnshownFrame::Failed, true, None),
        (UnshownFrame::Refused, false, None),
        (
            UnshownFrame::GpuFault(GpuFault::OutOfMemory),
            true,
            Some("GpuFault { fault: OutOfMemory }"),
        ),
    ] {
        let mut host = HeadlessHost::new(HeadlessWindow::new(40, 24));
        host.attach(&flui_widgets::SizedBox::new(10.0, 10.0))
            .expect("a fresh host has no root");
        host.leave_unshown(1, how);
        let first = flui_foundation::panic::catch(|| host.pump(Duration::ZERO));
        let raised = first.err().map(|payload| {
            let text = payload.text().unwrap_or_default().to_owned();
            drop(payload);
            text
        });
        match (dropped, &raised) {
            (Some(kind), Some(text)) => assert!(text.contains(kind), "{how:?}: {text}"),
            (None, None) => {}
            _ => panic!("{how:?}: the pump raised {raised:?}, expected {dropped:?}"),
        }
        assert_eq!(
            host.sink().submits(),
            0,
            "{how:?}: the first frame is unshown"
        );

        let _ = host.pump_until_settled(Duration::from_millis(16), 60);
        assert_eq!(
            host.sink().submits() > 0,
            retried,
            "{how:?}: retried without being asked: {retried}"
        );
        // The window's next change asks for a frame, which is shown.
        let primary = host.primary_window();
        host.set_scale_factor(
            primary,
            flui_foundation::geometry::DevicePixelRatio::try_new(2.0).expect("a ratio in range"),
        );
        let _ = host.pump_until_settled(Duration::from_millis(16), 60);
        assert!(
            host.sink().submits() > 0,
            "{how:?}: a frame the window asks for after a change is shown"
        );
    }
}

/// A system notice reaches the application's subscribers as a host delivers
/// it.
#[test]
fn a_system_notice_reaches_the_subscribers() {
    use flui_platform::{MemoryPressureLevel, SystemNotice};

    let heard = Rc::new(RefCell::new(Vec::new()));
    let host = HeadlessHost::new(HeadlessWindow::new(40, 24));
    host.attach(&HearsNotices {
        heard: Rc::clone(&heard),
    })
    .expect("a fresh host has no root");
    let mut host = host;
    let _ = host.pump(Duration::ZERO);

    host.notify(SystemNotice::MemoryPressure(MemoryPressureLevel::Critical));
    host.notify(SystemNotice::Wake);
    assert_eq!(
        *heard.borrow(),
        [
            format!(
                "{:?}",
                flui_platform::HostNotice::MemoryPressure(MemoryPressureLevel::Critical)
            ),
            format!("{:?}", flui_platform::HostNotice::Wake),
        ]
    );
}

/// Records every host notice its window hears.
#[derive(Clone)]
struct HearsNotices {
    heard: Rc<RefCell<Vec<String>>>,
}

/// Holds the subscription for its drop alone.
struct HearsNoticesState {
    _subscription: flui_view::HostNoticeSubscription,
}

impl StatefulView for HearsNotices {
    type State = HearsNoticesState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let heard = Rc::clone(&self.heard);
        HearsNoticesState {
            _subscription: ctx
                .lifecycle_handle()
                .expect("a hosted window has a lifecycle")
                .subscribe_notices(move |notice| heard.borrow_mut().push(format!("{notice:?}")))
                .expect("the window is open"),
        }
    }
}

impl View for HearsNotices {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateful(self)
    }
}

impl ViewState<HearsNotices> for HearsNoticesState {
    fn build(&self, _view: &HearsNotices, _ctx: &dyn BuildContext) -> impl IntoView {
        flui_widgets::SizedBox::new(10.0, 10.0)
    }
}

/// Records the platform its subtree follows at each build.
#[derive(Clone, flui_view::prelude::StatelessView)]
struct ReadsConvention {
    seen: Rc<Cell<Option<flui_platform::TargetPlatform>>>,
}

impl flui_view::prelude::StatelessView for ReadsConvention {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        self.seen
            .set(Some(flui_view::environment::PlatformConvention::of(ctx)));
        flui_widgets::SizedBox::shrink()
    }
}

/// The tree follows the platform its window names, never the machine that
/// runs it: without one the neutral conventions, and a `PlatformConvention`
/// wrapper overrides the window's for its subtree.
#[test]
fn the_tree_follows_the_platform_its_window_names() {
    use flui_platform::TargetPlatform;
    use flui_view::environment::PlatformConvention;

    for (named, wrapped, expected) in [
        (None, None, TargetPlatform::Unknown),
        (Some(TargetPlatform::MacOS), None, TargetPlatform::MacOS),
        (Some(TargetPlatform::Android), None, TargetPlatform::Android),
        (
            Some(TargetPlatform::Windows),
            Some(TargetPlatform::iOS),
            TargetPlatform::iOS,
        ),
    ] {
        let mut window = HeadlessWindow::new(40, 24);
        if let Some(platform) = named {
            window = window.with_platform(platform);
        }
        let mut host = HeadlessHost::new(window);
        let seen = Rc::new(Cell::new(None));
        let reader = ReadsConvention {
            seen: Rc::clone(&seen),
        };
        match wrapped {
            Some(platform) => host.attach(&PlatformConvention::new(platform, reader)),
            None => host.attach(&reader),
        }
        .expect("attach");
        let _ = host.pump(Duration::from_millis(16));
        assert_eq!(
            seen.get(),
            Some(expected),
            "named {named:?}, wrapped {wrapped:?}"
        );
    }
}

/// An arena member that counts its accepted verdict and may panic in it.
struct VerdictMember {
    accepted: Rc<Cell<usize>>,
    panics: bool,
}

impl flui_interaction::gesture::GestureArenaMember for VerdictMember {
    fn accept_gesture(&self, _: flui_interaction::gesture::GestureContest) {
        self.accepted.set(self.accepted.get() + 1);
        assert!(!self.panics, "flush verdict");
    }

    fn reject_gesture(&self, _: flui_interaction::gesture::GestureContest) {}
}

/// One dispatch whose handler (`on_pointer_down`) and whose deferred arena
/// verdict panic as the row says: the host's `contain` and `resume` raise
/// what the runtime raised, a verdict's panic alone included.
///
/// The UI runtime drains deferred verdicts itself, after a handler panic
/// included, and decides row (true, true) by its own fold; the host's flush
/// finds nothing here and is pinned by the contact-move tests below.
#[test]
fn a_dispatch_resumes_the_runtimes_raise_of_its_handler_and_verdict_panics() {
    use flui_foundation::geometry::Offset;
    use flui_interaction::{events::PointerKind, ids::PointerId, testing::input::pointer_down};
    use flui_platform::PlatformInput;

    for (handler_panics, flush_panics, raised) in [
        (false, false, None),
        (true, false, Some("handler down")),
        (false, true, Some("flush verdict")),
        (true, true, Some("handler down")),
    ] {
        let mut host = HeadlessHost::new(HeadlessWindow::new(40, 40));
        host.attach(
            &flui_widgets::Listener::new()
                .behavior(flui_interaction::pointer::HitTestBehavior::Opaque)
                .on_pointer_down(move |_, _| assert!(!handler_panics, "handler down"))
                .child(flui_widgets::SizedBox::new(40.0, 40.0)),
        )
        .expect("a fresh host has no root yet");
        let _ = host.pump_next_frame();
        let accepted = Rc::new(Cell::new(0));
        let member = Rc::new(VerdictMember {
            accepted: Rc::clone(&accepted),
            panics: flush_panics,
        });
        let pointer = PointerId::new(std::num::NonZeroU64::new(900).expect("nonzero"));
        let _entry = host.arena().add(pointer, &member);
        host.arena().close(pointer);
        assert_eq!(accepted.get(), 0, "the lone verdict waits for the flush");

        let down = pointer_down(Offset::new(4.0, 6.0), PointerKind::Touch).expect("finite down");
        let result = flui_foundation::panic::catch(|| {
            host.dispatch(PlatformInput::Pointer(down));
        });

        let text = result.err().map(|payload| panic_text(payload.payload()));
        assert_eq!(
            text.as_deref(),
            raised,
            "handler {handler_panics}, flush {flush_panics}"
        );
        assert_eq!(
            accepted.get(),
            1,
            "the flush delivers the verdict, handler {handler_panics}, flush {flush_panics}"
        );
    }
}

/// Who queues the lone arena verdict a contact move's dispatch is to deliver.
#[derive(Clone, Copy, PartialEq, Eq)]
enum VerdictQueuedBy {
    /// The test, after the down and before the move is dispatched: the
    /// runtime's own drain finds it.
    Test,
    /// The move handler the host's flush runs, before it returns or panics:
    /// only the host's drain after the flush finds it.
    MoveHandler,
}

/// One contact `Move` dispatch under the given resampling policy, on a window
/// whose `on_pointer_move` handler panics when `handler_panics`, and whose
/// deferred arena verdict, queued by `queued_by`, panics when
/// `verdict_panics`.
///
/// Returns the raised panic text, the number of move deliveries and of accepted verdicts.
fn dispatch_contact_move(
    policy: flui_runtime::presentation::PointerResampling,
    handler_panics: bool,
    verdict_panics: bool,
    queued_by: VerdictQueuedBy,
) -> (Option<String>, usize, usize) {
    use flui_foundation::geometry::Offset;
    use flui_interaction::{
        events::PointerKind,
        gesture::GestureArenaEntry,
        ids::PointerId,
        testing::input::{pointer_down, pointer_move},
    };
    use flui_platform::PlatformInput;

    let mut host = HeadlessHost::new(HeadlessWindow::new(40, 40));
    let accepted = Rc::new(Cell::new(0));
    let member = Rc::new(VerdictMember {
        accepted: Rc::clone(&accepted),
        panics: verdict_panics,
    });
    let pointer = PointerId::new(std::num::NonZeroU64::new(901).expect("nonzero"));
    let entry: Rc<RefCell<Option<GestureArenaEntry>>> = Rc::new(RefCell::new(None));
    let moves = Rc::new(Cell::new(0));
    let counted = Rc::clone(&moves);
    let arena = host.arena().clone();
    let queued_member = Rc::clone(&member);
    let queued_entry = Rc::clone(&entry);
    host.attach(
        &flui_widgets::Listener::new()
            .behavior(flui_interaction::pointer::HitTestBehavior::Opaque)
            .on_pointer_move(move |_, _| {
                counted.set(counted.get() + 1);
                if queued_by == VerdictQueuedBy::MoveHandler && queued_entry.borrow().is_none() {
                    let added = arena.add(pointer, &queued_member);
                    *queued_entry.borrow_mut() = Some(added);
                    arena.close(pointer);
                }
                assert!(!handler_panics, "move handler");
            })
            .child(flui_widgets::SizedBox::new(40.0, 40.0)),
    )
    .expect("a fresh host has no root yet");
    let _ = host.pump_next_frame();
    host.set_pointer_resampling(host.primary_window(), policy)
        .expect("no contact holds the policy");
    let at = Offset::new(4.0, 6.0);
    host.dispatch(PlatformInput::Pointer(
        pointer_down(at, PointerKind::Touch).expect("finite down"),
    ));
    if queued_by == VerdictQueuedBy::Test {
        *entry.borrow_mut() = Some(host.arena().add(pointer, &member));
        host.arena().close(pointer);
    }

    let moved = pointer_move(at, PointerKind::Touch).expect("finite move");
    let result = flui_foundation::panic::catch(|| {
        host.dispatch(PlatformInput::Pointer(moved));
    });
    let text = result.err().map(|payload| panic_text(payload.payload()));
    (text, moves.get(), accepted.get())
}

/// The host's own flush after a dispatch: the runtime coalesces a contact move
/// and only the host's `flush_pending_moves` delivers it, so the panic of the
/// delivered handler is raised by the dispatch that queued it, and a verdict
/// that handler queued before it panicked is delivered by the host's drain in
/// the same dispatch.
#[test]
fn a_dispatch_flushes_its_queued_move_and_raises_the_handler_panic() {
    use VerdictQueuedBy::{MoveHandler, Test};
    use flui_runtime::presentation::PointerResampling::Disabled;

    assert_eq!(
        dispatch_contact_move(Disabled, false, false, Test),
        (None, 1, 1)
    );
    assert_eq!(
        dispatch_contact_move(Disabled, false, true, Test),
        (Some("flush verdict".into()), 1, 1)
    );
    assert_eq!(
        dispatch_contact_move(Disabled, true, true, Test),
        (Some("flush verdict".into()), 1, 1),
        "the runtime raises the verdict before the host flushes the move; the host keeps that first panic and drops the handler's"
    );
    assert_eq!(
        dispatch_contact_move(Disabled, true, false, Test),
        (Some("move handler".into()), 1, 1),
        "the move handler's panic is raised by the dispatch and the runtime's drain delivers the verdict"
    );
    assert_eq!(
        dispatch_contact_move(Disabled, true, false, MoveHandler),
        (Some("move handler".into()), 1, 1),
        "the handler's panic does not skip the host's drain of the verdict it queued"
    );
    assert_eq!(
        dispatch_contact_move(Disabled, false, false, MoveHandler),
        (None, 1, 1),
        "the host's drain delivers the verdict the handler queued"
    );
}

/// Under frame-aligned resampling the dispatch leaves the move queued: the
/// handler and the arena verdict wait for the frame.
#[test]
fn a_resampled_dispatch_leaves_its_move_queued() {
    use flui_runtime::presentation::PointerResampling::FrameAligned;

    assert_eq!(
        dispatch_contact_move(FrameAligned, true, false, VerdictQueuedBy::Test),
        (None, 0, 1),
        "the handler is not reached, the verdict still drains"
    );
}

/// A host with no view has no render root, and a surface embeds only at a
/// live node of the window's tree.
#[test]
fn a_surface_embeds_only_at_a_live_node_of_the_windows_tree() {
    use flui_runtime::ui_runtime::EmbedSurfaceError;

    let mut host = HeadlessHost::new(HeadlessWindow::new(100, 100));
    assert_eq!(host.render_root(), None, "no view is attached");
    host.attach(&flui_widgets::SizedBox::new(10.0, 10.0))
        .expect("a fresh host has no root");
    let _ = host.pump(Duration::ZERO);
    let root = host.render_root().expect("the attached view is mounted");
    host.embed_surface(root)
        .expect("the window's root is a box of its tree");
    let gone = flui_foundation::RenderId::new(1_000_000);
    assert_eq!(
        host.embed_surface(gone),
        Err(EmbedSurfaceError::UnknownRoot(gone))
    );
}

/// Each frame states the cadence its scene's motion tracks are sampled on (ADR-0439 §3): from
/// the frame's time on the host's clock, every refresh interval of the window's display, the
/// runtime's default while the display states none. No frame, no cadence.
///
/// Fails if the frame's cadence does not reach the sink, or is anchored on another clock.
#[test]
fn each_frame_states_its_cadence_on_the_host_clock() {
    let (mut host, _armed) = tripwire_ui_runtime(false);
    assert_eq!(host.sink().cadence(), None, "no frame has stated a cadence");
    let _ = host.pump(Duration::from_millis(40));
    let framed_at = host.clock().elapsed();
    let cadence = host.sink().cadence().expect("the frame stated a cadence");
    assert_eq!(
        cadence.anchor(),
        flui_layer::TrackTime::since_epoch(framed_at),
        "the cadence starts at the frame's time on the host's clock"
    );
    assert_eq!(
        cadence.interval(),
        flui_runtime::ui_runtime::DEFAULT_REFRESH_PERIOD,
        "a display that states no refresh period ticks at the runtime's default"
    );
}

/// A window that is not seen asks for no wake even while an animation runs in
/// it: the host's loop waits for input alone until the window is seen again,
/// when its frames come back. The hidden lifecycle disables frames, and no
/// host fact of an unseen window may arm a wake of its own.
#[test]
fn an_unseen_window_asks_for_no_wake_until_it_is_seen() {
    let mut host = HeadlessHost::new(HeadlessWindow::new(40, 40));
    host.attach(&crate::ticking::Ticking)
        .expect("the animation mounts");
    let _ = host.pump(Duration::from_millis(16));
    assert!(
        host.time_to_next_frame().is_some(),
        "a seen window keeps its animation's frames"
    );
    host.set_window_visible(false);
    let _ = host.pump(Duration::from_millis(16));
    assert_eq!(
        host.time_to_next_frame(),
        None,
        "unseen, the loop waits for input alone"
    );
    assert!(host.pump_next_frame().is_none(), "and pumps nothing");
    host.set_window_visible(true);
    assert!(
        host.time_to_next_frame().is_some(),
        "seen again, the animation asks for its frames"
    );
}

/// A window opened beside the focused one takes the focus, as a native host
/// reports it once the window is installed: the first window steps down to
/// `Inactive`.
#[test]
fn opening_a_second_window_makes_the_first_inactive() {
    #[derive(Clone)]
    struct LifecycleLog {
        states: Rc<RefCell<Vec<AppLifecycleState>>>,
    }

    struct LifecycleLogState {
        _observation: flui_view::LifecycleSubscription,
    }

    impl StatefulView for LifecycleLog {
        type State = LifecycleLogState;

        fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
            let states = Rc::clone(&self.states);
            let (_, observation) = ctx
                .lifecycle_handle()
                .expect("a hosted window has a lifecycle")
                .subscribe(move |state| states.borrow_mut().push(state))
                .expect("the window is open");
            LifecycleLogState {
                _observation: observation,
            }
        }
    }

    impl View for LifecycleLog {
        fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
            flui_view::element::ElementKind::stateful(self)
        }
    }

    impl ViewState<LifecycleLog> for LifecycleLogState {
        fn build(&self, _view: &LifecycleLog, _ctx: &dyn BuildContext) -> impl IntoView {
            flui_widgets::SizedBox::new(40.0, 40.0)
        }
    }

    let states = Rc::new(RefCell::new(Vec::new()));
    let view = LifecycleLog {
        states: Rc::clone(&states),
    };
    let mut host = HeadlessHost::new(HeadlessWindow::new(100, 100));
    host.attach(&view).expect("the view mounts");
    let _ = host.pump(Duration::ZERO);
    states.borrow_mut().clear();
    host.open_window(HeadlessWindow::new(100, 100));
    assert_eq!(*states.borrow(), [AppLifecycleState::Inactive]);
}
