//! OS drags reach the receivers under the pointer, a drag's value stays in its runtime, and the
//! host starts an OS session only once its callback is over (ADR-0211), exercised through the
//! headless platform's OS drag session and an [`OwnerHost`].

use std::cell::{Cell, RefCell};
use std::num::NonZeroU64;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::task::{Context, Poll, Waker};

use flui_foundation::geometry::{Offset, Point};
use flui_foundation::{IdMint, PresentationAddress, PresentationId, PressId};
use flui_interaction::drag::{
    AllowedActions, DragFetch, DragHandle, DragItem, DragOutcome, DragPoint, DragScope,
    DragSession, DragStage, DragStart, DragView, DropReceiver, DropReceiverSlot, MoveOutcome,
    ProcessNonce,
};
use flui_interaction::pointer::{HitMetadata, LocalPayloadTarget};
use flui_native::testing::{HeadlessDragAndDrop, HeadlessHostWindow, HeadlessPlatform};
use flui_native::{HostWindow, Platform};
use flui_objects::RenderMetadata;
use flui_platform::WindowOptions;
use flui_platform::transfer::data::{
    DropFeedback, TransferActions, TransferFormat, TransferLimits, TransferPayload,
};
use flui_platform::transfer::drag::{DragError, OsDragRequest, OsDragStart, PlatformDragSource};
use flui_platform::{
    DispatchEventResult, PlatformInput, PlatformWindow, Unsupported, UnsupportedReason,
    WindowExecutionState,
};
use flui_testing::window_handler::RecordingWindowHandler;

/// A drag the OS cannot take: the window has no drag source.
const NO_OS_DRAG: DragError =
    DragError::Unsupported(Unsupported::new(UnsupportedReason::NotOnThisPlatform));
use flui_interaction::pointer::HitTestBehavior;
use flui_rendering::layout::Mounted;
use flui_rendering::protocol::BoxProtocol;
use flui_runtime::owner::{OwnerEffects, OwnerHost, PresentationDispatcher, RuntimeOperation};
use flui_runtime::presentation::PresentationWindow;
use flui_runtime::sink::SubmitVerdict;
use flui_runtime::ui_runtime::{RuntimeHostServices, UiRuntime};
use flui_view::{Child, RenderObjectContext, RenderView, impl_render_view};
use flui_widgets::SizedBox;

use crate::HostInputExt as _;

const COPY: TransferActions = TransferActions::COPY;
const MOVE: TransferActions = TransferActions::MOVE;

/// What a test receiver saw of each drag it was asked about.
#[derive(Default)]
struct Seen {
    events: RefCell<Vec<String>>,
    scopes: RefCell<Vec<DragScope>>,
    values: RefCell<Vec<Option<i32>>>,
    fetches: RefCell<Vec<DragFetch>>,
}

struct Receiver {
    seen: Rc<Seen>,
    answer: Cell<Option<TransferActions>>,
    fetch_text: bool,
}

impl DropReceiver for Receiver {
    fn drag_entered(&self, drag: &DragView<'_>, _at: DragPoint) -> DropFeedback {
        self.seen.events.borrow_mut().push("enter".to_owned());
        self.seen.scopes.borrow_mut().push(drag.scope());
        self.seen
            .values
            .borrow_mut()
            .push(drag.value::<i32>().copied());
        if self.fetch_text
            && let Some(fetch) = drag.request(&TransferFormat::Text, TransferLimits::default())
        {
            self.seen.fetches.borrow_mut().push(fetch);
        }
        DropFeedback {
            accept: self.answer.get(),
        }
    }

    fn drag_moved(&self, _drag: &DragView<'_>, _at: DragPoint) -> DropFeedback {
        DropFeedback {
            accept: self.answer.get(),
        }
    }

    fn drag_left(&self, _drag: &DragView<'_>) {
        self.seen.events.borrow_mut().push("left".to_owned());
    }

    fn dropped(&self, drag: &DragView<'_>, _at: DragPoint, action: TransferActions) {
        self.seen
            .events
            .borrow_mut()
            .push(format!("dropped {}", action.bits()));
        self.seen
            .values
            .borrow_mut()
            .push(drag.value::<i32>().copied());
    }
}

/// A box that registers a receiver where hit tests find it.
#[derive(Clone)]
struct ReceiverAnchor {
    slot: Rc<DropReceiverSlot>,
    child: Child,
}

impl RenderView for ReceiverAnchor {
    type Protocol = BoxProtocol;
    type RenderObject = Mounted<RenderMetadata>;

    fn create_render_object(&self, ctx: &RenderObjectContext<'_>) -> Self::RenderObject {
        let target = ctx
            .register_local_payload(Rc::clone(&self.slot) as Rc<dyn std::any::Any>)
            .expect("the runtime's lane is active while mounting");
        Mounted::new(RenderMetadata::new(
            Some(HitMetadata::new(target)),
            HitTestBehavior::Translucent,
        ))
    }

    fn update_render_object(
        &self,
        _ctx: &RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        debug_assert!(
            render_object
                .configuration()
                .metadata_as::<LocalPayloadTarget>()
                .is_some()
        );
        flui_rendering::RenderUpdateImpact::NONE
    }

    fn did_unmount_render_object(
        &self,
        ctx: &RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) {
        // As `DropTarget` does: an unmounted receiver no longer resolves. At the runtime's
        // teardown the lane owner is gone already and answers `OwnerGone`, which is not this
        // test's concern.
        if let Some(target) = render_object
            .configuration()
            .metadata_as::<LocalPayloadTarget>()
            .cloned()
        {
            let _already_withdrawn = ctx.unregister_local_payload(target);
        }
        let _ = render_object.update(&mut RenderMetadata::new(None, HitTestBehavior::Translucent));
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(ReceiverAnchor);

/// A root that shows its receiver until `shown` is cleared and the handle it publishes in
/// `rebuild` is scheduled, so a build unmounts the receiver.
#[derive(Clone, flui_view::prelude::StatefulView)]
struct Removable {
    shown: Rc<Cell<bool>>,
    rebuild: Rc<RefCell<Option<flui_view::RebuildHandle>>>,
    receiver: ReceiverAnchor,
}

struct RemovableState;

impl flui_view::StatefulView for Removable {
    type State = RemovableState;

    fn create_state(&self, ctx: &dyn flui_view::LifecycleContext) -> Self::State {
        *self.rebuild.borrow_mut() = Some(ctx.rebuild_handle());
        RemovableState
    }
}

impl flui_view::ViewState<Removable> for RemovableState {
    fn build(&self, view: &Removable, _: &dyn flui_view::BuildContext) -> impl flui_view::IntoView {
        if view.shown.get() {
            flui_view::BoxedView::new(view.receiver.clone())
        } else {
            flui_view::BoxedView::new(SizedBox::new(300.0, 200.0))
        }
    }
}

fn receiver(answer: Option<TransferActions>, fetch_text: bool) -> (Rc<Seen>, ReceiverAnchor) {
    let seen = Rc::new(Seen::default());
    let anchor = receiver_into(&seen, answer, fetch_text);
    (seen, anchor)
}

/// A receiver that records into `seen`, so several receivers share one order.
fn receiver_into(
    seen: &Rc<Seen>,
    answer: Option<TransferActions>,
    fetch_text: bool,
) -> ReceiverAnchor {
    let slot = Rc::new(DropReceiverSlot(Rc::new(Receiver {
        seen: Rc::clone(seen),
        answer: Cell::new(answer),
        fetch_text,
    })));
    ReceiverAnchor {
        slot,
        child: Child::some(SizedBox::new(300.0, 200.0)),
    }
}

struct Sink;

impl flui_runtime::sink::FrameSink for Sink {
    fn surface_size(&mut self) -> (u32, u32) {
        (800, 600)
    }
    fn submit(
        &mut self,
        _epoch: flui_foundation::FrameEpoch,
        _: flui_layer::ScenePublication,
    ) -> flui_runtime::sink::SubmitVerdict {
        flui_runtime::sink::SubmitVerdict::Presented
    }
}

/// Native effects these rows never need beyond what the owner asks of every host.
struct Effects;

impl OwnerEffects for Effects {
    fn finish_install(
        &self,
        _: PresentationAddress,
        _: flui_runtime::owner::InitializationOutcome,
        _: flui_runtime::owner::RecoveryState,
    ) {
    }
    fn runtime_lifecycle(
        &self,
        _: flui_foundation::UiRuntimeId,
        _: flui_scheduler::AppLifecycleState,
    ) {
    }
    fn runtimes_stopped(&self, _: flui_runtime::owner::RecoveryState) {}
    fn frame(&self, _: PresentationAddress, _: &mut UiRuntime) {}
    fn commit_install(
        &self,
        _: flui_runtime::owner::InstallToken,
        _: flui_runtime::owner::RecoveryState,
    ) -> Option<flui_runtime::owner::InstallInitialization> {
        panic!("no pending install");
    }
    fn retire_host(&self, _: &[PresentationAddress], _: flui_runtime::owner::RecoveryState) {}
    fn cancel_install(
        &self,
        _: flui_runtime::owner::InstallToken,
        _: flui_runtime::owner::RecoveryState,
    ) {
        panic!("no pending install");
    }
    fn resize_surface(&self, _: PresentationAddress, _: flui_foundation::geometry::WindowMetrics) {}
    fn retire_presentation(&self, _: PresentationAddress, _: Option<PresentationAddress>) {}
    fn after_turn(&self, _: flui_runtime::owner::RecoveryState) {}
    fn request_continuation(&self) -> bool {
        true
    }
}

/// A sink that answers every frame with its verdict.
struct Answering(SubmitVerdict);

impl flui_runtime::sink::FrameSink for Answering {
    fn surface_size(&mut self) -> (u32, u32) {
        (800, 600)
    }
    fn submit(
        &mut self,
        _epoch: flui_foundation::FrameEpoch,
        _: flui_layer::ScenePublication,
    ) -> SubmitVerdict {
        self.0
    }
}

/// [`Effects`] whose frames are drawn, through a sink that answers them with its verdict.
struct Framing(SubmitVerdict);

impl OwnerEffects for Framing {
    fn finish_install(
        &self,
        address: PresentationAddress,
        outcome: flui_runtime::owner::InitializationOutcome,
        recovery: flui_runtime::owner::RecoveryState,
    ) {
        Effects.finish_install(address, outcome, recovery);
    }
    fn runtime_lifecycle(
        &self,
        id: flui_foundation::UiRuntimeId,
        state: flui_scheduler::AppLifecycleState,
    ) {
        Effects.runtime_lifecycle(id, state);
    }
    fn runtimes_stopped(&self, recovery: flui_runtime::owner::RecoveryState) {
        Effects.runtimes_stopped(recovery);
    }
    fn frame(&self, _: PresentationAddress, runtime: &mut UiRuntime) {
        let _ = runtime.pump(
            &mut flui_runtime::pump::SampledClock(web_time::Instant::now()),
            &mut Answering(self.0),
        );
    }
    fn commit_install(
        &self,
        token: flui_runtime::owner::InstallToken,
        recovery: flui_runtime::owner::RecoveryState,
    ) -> Option<flui_runtime::owner::InstallInitialization> {
        Effects.commit_install(token, recovery)
    }
    fn retire_host(
        &self,
        addresses: &[PresentationAddress],
        recovery: flui_runtime::owner::RecoveryState,
    ) {
        Effects.retire_host(addresses, recovery);
    }
    fn cancel_install(
        &self,
        token: flui_runtime::owner::InstallToken,
        recovery: flui_runtime::owner::RecoveryState,
    ) {
        Effects.cancel_install(token, recovery);
    }
    fn resize_surface(
        &self,
        address: PresentationAddress,
        metrics: flui_foundation::geometry::WindowMetrics,
    ) {
        Effects.resize_surface(address, metrics);
    }
    fn retire_presentation(&self, address: PresentationAddress, next: Option<PresentationAddress>) {
        Effects.retire_presentation(address, next);
    }
    fn after_turn(&self, recovery: flui_runtime::owner::RecoveryState) {
        Effects.after_turn(recovery);
    }
    fn request_continuation(&self) -> bool {
        Effects.request_continuation()
    }
}

fn nonce() -> ProcessNonce {
    ProcessNonce::from_raw(NonZeroU64::new(0x000d_15c0).expect("nonzero"))
}

/// A headless window and the handler it was opened with.
struct Window {
    host: Rc<dyn HostWindow>,
    handler: Rc<RecordingWindowHandler>,
}

impl std::ops::Deref for Window {
    type Target = Rc<dyn HostWindow>;

    fn deref(&self) -> &Self::Target {
        &self.host
    }
}

fn open(platform: &HeadlessPlatform) -> (Window, PresentationWindow) {
    let handler = RecordingWindowHandler::new();
    let window = platform
        .open_window(WindowOptions::default(), handler.clone())
        .expect("headless window");
    let accessibility = window.accessibility();
    (
        Window {
            host: Rc::clone(&window),
            handler,
        },
        PresentationWindow::new(window, accessibility),
    )
}

/// A runtime over `window` that answers the OS through `platform`'s one source, in the
/// platform instance `nonce` names.
fn runtime_over(
    platform: &HeadlessPlatform,
    window: PresentationWindow,
    nonce: ProcessNonce,
) -> UiRuntime {
    UiRuntime::try_new(
        window,
        1.0,
        RuntimeHostServices::new(
            Arc::new(|| {}),
            Arc::new(AtomicBool::new(false)),
            &flui_painting::FontCollection::new(),
            flui_scheduler::ClockSource::Platform,
        )
        .with_data_transfer(flui_native::testing::data_transfer(platform))
        .with_process_nonce(nonce),
    )
    .expect("runtime")
}

/// Mount `root` in `presentation` and lay it out, so hit tests find its receiver.
fn mount<V: flui_view::View + Clone + 'static>(
    runtime: &mut UiRuntime,
    presentation: PresentationId,
    root: &V,
) {
    runtime
        .attach_root_widget_to(presentation, root)
        .expect("root");
    runtime.synchronize_window_snapshot(presentation, WindowExecutionState::Running, true, true);
}

/// Publish `runtime` and route each window's input to its presentation through the owner.
fn publish(
    owner: &OwnerHost,
    runtime: UiRuntime,
    windows: &[(&Window, PresentationId)],
) -> Vec<PresentationDispatcher> {
    publish_at(owner, runtime, windows).0
}

/// [`publish`], with the address the runtime was published at.
fn publish_at(
    owner: &OwnerHost,
    mut runtime: UiRuntime,
    windows: &[(&Window, PresentationId)],
) -> (Vec<PresentationDispatcher>, PresentationAddress) {
    let _ = runtime.pump(
        &mut flui_runtime::pump::SampledClock(web_time::Instant::now()),
        &mut Sink,
    );
    runtime.update_host_lifecycle(flui_scheduler::AppLifecycleState::Resumed);
    let address = owner
        .publication(owner.prepare_runtime(runtime))
        .expect("publish")
        .commit();
    let dispatchers = windows
        .iter()
        .map(|(window, presentation)| {
            let dispatcher = owner
                .presentation_dispatcher(PresentationAddress {
                    presentation_id: *presentation,
                    ..address
                })
                .expect("input authority");
            let routed = dispatcher.clone();
            window.handler.react_to_input(move |input: PlatformInput| {
                let _ = routed.input(input, &Effects);
                DispatchEventResult::resolved(false, false)
            });
            dispatcher
        })
        .collect();
    (dispatchers, address)
}

struct World {
    owner: OwnerHost,
    dnd: HeadlessDragAndDrop,
    handle: DragHandle,
    runtime: flui_foundation::UiRuntimeId,
    primary: PresentationId,
    secondary: PresentationId,
    first: Window,
    second: Window,
    dispatchers: Vec<PresentationDispatcher>,
    /// Where the runtime was published, which names each presentation's frame authority.
    address: PresentationAddress,
    _platform: HeadlessPlatform,
}

/// One runtime with two presentations over two headless windows, each holding a receiver.
fn world<V: flui_view::View + Clone + 'static>(
    first: &V,
    second: &ReceiverAnchor,
    timing: OsDragStart,
) -> World {
    world_on(HeadlessPlatform::new().with_os_drag(timing), first, second)
}

/// Where the second window's content begins on the desktop, right of the first's.
const SECOND_AT: f64 = 1000.0;

/// [`world`] on one desktop: the first window at its origin, the second
/// [`SECOND_AT`] to its right, with a strip of bare desktop between them.
fn side_by_side(first: &ReceiverAnchor, second: &ReceiverAnchor) -> World {
    let platform = HeadlessPlatform::new()
        .with_os_drag(OsDragStart::OnLeavingWindow)
        .with_window_placement();
    let world = world_on(platform, first, second);
    headless(&world.second).simulate_move(Point::new(SECOND_AT, 0.0));
    world
}

fn headless(window: &Rc<dyn HostWindow>) -> &HeadlessHostWindow {
    (&**window as &dyn std::any::Any)
        .downcast_ref::<HeadlessHostWindow>()
        .expect("a headless window")
}

fn world_on<V: flui_view::View + Clone + 'static>(
    platform: HeadlessPlatform,
    first: &V,
    second: &ReceiverAnchor,
) -> World {
    let dnd = platform.drag_and_drop();
    let (window_a, presentation_a) = open(&platform);
    let (window_b, presentation_b) = open(&platform);
    let mut runtime = runtime_over(&platform, presentation_a, nonce());
    let primary = runtime.presentation_id();
    let assembled = runtime
        .assemble_presentation(presentation_b)
        .expect("the presentation is assembled");
    let secondary = runtime.install_presentation(assembled);
    // A pump submits the scene of one presentation, so each window's tree is shown by a frame
    // of its own: a drag answers from the tree its window shows (ADR-0211 §16).
    mount(&mut runtime, secondary, second);
    let _ = runtime.pump(
        &mut flui_runtime::pump::SampledClock(web_time::Instant::now()),
        &mut Sink,
    );
    mount(&mut runtime, primary, first);
    let handle = runtime.drag_handle();
    let id = runtime.id();
    let owner = OwnerHost::new();
    let (dispatchers, address) = publish_at(
        &owner,
        runtime,
        &[(&window_a, primary), (&window_b, secondary)],
    );
    World {
        owner,
        dnd,
        handle,
        runtime: id,
        primary,
        secondary,
        first: window_a,
        second: window_b,
        dispatchers,
        address,
        _platform: platform,
    }
}

impl World {
    /// Draw a frame of the first window's whole tree, answered `verdict`: a `NotShown` one leaves
    /// the window showing a frame its tree has moved past.
    fn draw_first(&self, verdict: SubmitVerdict) {
        let frames = self
            .owner
            .frame_dispatcher(PresentationAddress {
                presentation_id: self.primary,
                ..self.address
            })
            .expect("frame authority");
        frames
            .surface_restored(&Framing(verdict))
            .expect("the owner admits the repaint");
        frames
            .deliver(crate::VSYNC, &Framing(verdict))
            .expect("the owner admits the frame");
    }

    /// Run `body` in an owner callback of the first presentation, as pointer dispatch runs.
    fn in_callback(&self, body: impl FnOnce() + 'static) {
        self.dispatchers[0]
            .test_callback(Box::new(move |runtime| runtime.enter(|_| body())), &Effects)
            .expect("the owner admits the callback");
    }

    /// A drag of `items` from the first window.
    fn start(&self, items: Vec<DragItem>, allowed: AllowedActions) -> Rc<DragSession> {
        self.start_in(self.primary, &self.first, items, allowed)
    }

    /// A drag of `items` from `presentation`'s `window`.
    fn start_in(
        &self,
        presentation: PresentationId,
        window: &Rc<dyn HostWindow>,
        items: Vec<DragItem>,
        allowed: AllowedActions,
    ) -> Rc<DragSession> {
        let window = as_platform(window);
        Rc::new(
            self.handle
                .start(DragStart::new(presentation, items, allowed).window(Rc::downgrade(&window)))
                .expect("a drag starts"),
        )
    }

    /// Move `session`'s pointer to `at`, in its source window's coordinates,
    /// inside an owner callback as pointer dispatch moves it.
    fn move_to(&self, session: &Rc<DragSession>, at: (f64, f64)) -> MoveOutcome {
        let seen = Rc::new(Cell::new(None));
        let (session, inside) = (Rc::clone(session), Rc::clone(&seen));
        self.in_callback(move || {
            inside.set(session.pointer_moved(Offset::new(at.0, at.1), None).ok());
        });
        seen.get().expect("the session is live")
    }

    /// Lift `session`'s contact at `at`, in its source window's coordinates.
    fn release_at(&self, session: &Rc<DragSession>, at: (f64, f64)) -> Option<DragOutcome> {
        let seen = Rc::new(Cell::new(None));
        let (session, inside) = (Rc::clone(session), Rc::clone(&seen));
        self.in_callback(move || {
            let released = session.pointer_released(Offset::new(at.0, at.1), None);
            inside.set(Some(released.expect("the session is live")));
        });
        seen.get().expect("the callback ran")
    }

    /// Move `session`'s pointer out of the first window inside an owner callback.
    fn leave_window(&self, session: &Rc<DragSession>) -> MoveOutcome {
        // Read inside the callback, asserted outside it: the owner contains a callback's panic.
        let seen = Rc::new(Cell::new(None));
        let (session, inside) = (Rc::clone(session), Rc::clone(&seen));
        let dnd = self.dnd.clone();
        self.in_callback(move || {
            let outcome = session
                .pointer_moved(Offset::new(100_000.0, 10.0), None)
                .ok();
            inside.set(Some((outcome, dnd.is_active())));
        });
        let (outcome, started_inside) = seen.get().expect("the callback ran");
        assert!(
            !started_inside,
            "the OS session never starts inside the callback that decided on it"
        );
        outcome.expect("live")
    }
}

fn as_platform(window: &Rc<dyn HostWindow>) -> Rc<dyn PlatformWindow> {
    window.clone()
}

fn poll_text(fetch: DragFetch) -> String {
    let mut fetch = std::pin::pin!(fetch);
    let mut context = Context::from_waker(Waker::noop());
    match std::future::Future::poll(fetch.as_mut(), &mut context) {
        Poll::Ready(Ok(TransferPayload::Text(text))) => text,
        other => panic!("the text was not delivered: {other:?}"),
    }
}

fn a_drag_from_another_application_reaches_the_receiver_under_it() {
    let (first_seen, first) = receiver(Some(COPY), true);
    let (_second_seen, second) = receiver(None, false);
    let world = world(&first, &second, OsDragStart::OnLeavingWindow);
    world
        .dnd
        .start_foreign(
            vec![(
                TransferFormat::Text,
                TransferPayload::Text("from afar".to_owned()),
            )],
            COPY,
        )
        .expect("no session runs yet");
    world
        .dnd
        .hover(world.first.id(), Point::new(10.0, 10.0))
        .expect("a session runs");
    assert_eq!(*first_seen.scopes.borrow(), [DragScope::External]);
    assert_eq!(
        world.dnd.cached_feedback(),
        Some(DropFeedback { accept: Some(COPY) }),
        "the receiver's answer is what the OS is told"
    );
    assert_eq!(world.dnd.drop_here().expect("a session runs"), Some(COPY));
    assert_eq!(
        *first_seen.events.borrow(),
        ["enter".to_owned(), format!("dropped {}", COPY.bits())]
    );
    let fetch = first_seen
        .fetches
        .borrow_mut()
        .pop()
        .expect("asked for the text");
    assert_eq!(poll_text(fetch), "from afar");
    assert!(!world.dnd.is_active());
}

fn a_drop_stays_open_at_the_os_until_its_request_resolves() {
    let (seen, first) = receiver(Some(COPY), true);
    let (_unused, second) = receiver(None, false);
    let world = world(&first, &second, OsDragStart::OnLeavingWindow);
    world.dnd.hold_answers();
    world
        .dnd
        .start_foreign(
            vec![(
                TransferFormat::Text,
                TransferPayload::Text("later".to_owned()),
            )],
            COPY,
        )
        .expect("no session runs yet");
    world
        .dnd
        .hover(world.first.id(), Point::new(10.0, 10.0))
        .expect("a session runs");
    assert_eq!(world.dnd.drop_here().expect("a session runs"), Some(COPY));
    assert_eq!(
        world.dnd.open_offers(),
        1,
        "the request made on entry is outstanding"
    );
    world.dnd.answer_held();
    let fetch = seen.fetches.borrow_mut().pop().expect("asked for the text");
    assert_eq!(poll_text(fetch), "later");
    let background = world
        .owner
        .runtime_dispatcher(world.runtime)
        .expect("background authority");
    background
        .deliver(RuntimeOperation::Background, &Effects)
        .expect("the owner admits the turn");
    assert_eq!(
        world.dnd.open_offers(),
        0,
        "the runtime's next turn tells the OS the target is done"
    );
}

/// The last window closes with a drop its receiver is still taking: the OS hears that the drop is
/// over, since no turn of the runtime comes after to tell it.
fn a_drop_still_being_taken_ends_with_the_last_window() {
    let (seen, first) = receiver(Some(COPY), true);
    let (_unused, second) = receiver(None, false);
    let world = world(&first, &second, OsDragStart::OnLeavingWindow);
    world.dnd.hold_answers();
    start_foreign(&world);
    world
        .dnd
        .hover(world.first.id(), Point::new(10.0, 10.0))
        .expect("a session runs");
    assert_eq!(world.dnd.drop_here().expect("a session runs"), Some(COPY));
    assert_eq!(seen.fetches.borrow().len(), 1, "asked for the text");
    world.dispatchers[1]
        .close(&Effects)
        .expect("the owner admits the close");
    assert_eq!(
        world.dnd.open_offers(),
        1,
        "the drop's window is still open"
    );
    world.dispatchers[0]
        .close(&Effects)
        .expect("the owner admits the close");
    assert_eq!(world.dnd.open_offers(), 0, "nobody is left to conclude it");
    assert!(
        !world.dnd.is_active(),
        "its source hears that the drag is over"
    );
}

/// A move of the first window's item, hovering the second window, whose receiver accepts it.
fn hovering_the_second_window() -> (World, Rc<Seen>, Rc<DragSession>) {
    let (_unused, first) = receiver(None, false);
    let (seen, second) = receiver(Some(MOVE), false);
    let world = world(&first, &second, OsDragStart::OnLeavingWindow);
    let session = world.start(
        vec![DragItem::new().with_value(42_i32)],
        AllowedActions::within(MOVE),
    );
    assert_eq!(world.leave_window(&session), MoveOutcome::Escalating);
    world
        .dnd
        .hover(world.second.id(), Point::new(10.0, 10.0))
        .expect("a session runs");
    assert_eq!(events(&seen), ["enter"]);
    (world, seen, session)
}

/// A window suspended under a drag takes no input, so its receiver hears of nothing but the end:
/// the drag leaves it, and a drop over the window is told to the source as failed. The source of a
/// move would delete an item nobody took otherwise.
fn a_drag_over_a_suspended_window_ends_when_it_leaves_or_drops() {
    for dropped in [true, false] {
        let (world, seen, session) = hovering_the_second_window();
        let secondary = world.secondary;
        world.dispatchers[1]
            .test_callback(
                Box::new(move |runtime| {
                    runtime.synchronize_window_snapshot(
                        secondary,
                        WindowExecutionState::Suspended,
                        true,
                        true,
                    );
                }),
                &Effects,
            )
            .expect("the owner admits the callback");
        if dropped {
            assert_eq!(world.dnd.drop_here().expect("a session runs"), Some(MOVE));
            assert_eq!(session.outcome(), Some(DragOutcome::Cancelled));
        } else {
            world.dnd.leave();
            assert_eq!(session.outcome(), None, "the drag goes on");
        }
        assert_eq!(events(&seen), ["enter", "left"], "dropped: {dropped}");
        assert_eq!(world.dnd.open_offers(), 0, "dropped: {dropped}");
    }
}

/// A drop waits behind the close of the window it is on, so it finds nothing to take it there: its
/// source hears that it failed.
fn a_drop_behind_the_close_of_its_window_is_told_as_failed() {
    let (world, seen, session) = hovering_the_second_window();
    let (closing, dnd) = (world.dispatchers[1].clone(), world.dnd.clone());
    let dropped = Rc::new(Cell::new(None));
    let inside = Rc::clone(&dropped);
    world.in_callback(move || {
        closing.close(&Effects).expect("the owner admits the close");
        inside.set(dnd.drop_here().ok().flatten());
    });
    assert_eq!(dropped.get(), Some(MOVE), "the OS drops on the open window");
    assert_eq!(events(&seen), ["enter", "left"]);
    assert_eq!(session.outcome(), Some(DragOutcome::Cancelled));
    assert_eq!(world.dnd.open_offers(), 0);
}

/// A drag from another application over the first window, offering text and allowing a copy.
fn start_foreign(world: &World) {
    world
        .dnd
        .start_foreign(
            vec![(
                TransferFormat::Text,
                TransferPayload::Text("held".to_owned()),
            )],
            COPY,
        )
        .expect("no session runs yet");
}

fn a_drag_over_a_window_whose_frame_was_withheld_waits_for_the_frame_that_shows_the_tree() {
    let (seen, first) = receiver(Some(COPY), false);
    let (_unused, second) = receiver(None, false);
    let world = world(&first, &second, OsDragStart::OnLeavingWindow);
    world.draw_first(SubmitVerdict::NotShown);
    start_foreign(&world);
    world
        .dnd
        .hover(world.first.id(), Point::new(10.0, 10.0))
        .expect("a session runs");
    assert!(
        events(&seen).is_empty(),
        "no receiver answers from a tree its window does not show"
    );
    assert_eq!(
        world.dnd.cached_feedback(),
        Some(DropFeedback { accept: None }),
        "the OS keeps the answer it had"
    );
    world.draw_first(SubmitVerdict::Presented);
    assert_eq!(
        events(&seen),
        ["enter"],
        "the frame that shows the tree delivers the hover"
    );
    assert_eq!(
        world.dnd.cached_feedback(),
        Some(DropFeedback { accept: Some(COPY) })
    );
    assert_eq!(world.dnd.drop_here().expect("a session runs"), Some(COPY));
    assert_eq!(
        events(&seen),
        ["enter".to_owned(), format!("dropped {}", COPY.bits())]
    );
}

fn a_drop_on_a_window_whose_frame_was_withheld_lands_where_the_os_was_told() {
    let (seen, first) = receiver(Some(COPY), false);
    let (_unused, second) = receiver(None, false);
    let world = world(&first, &second, OsDragStart::OnLeavingWindow);
    start_foreign(&world);
    world
        .dnd
        .hover(world.first.id(), Point::new(10.0, 10.0))
        .expect("a session runs");
    assert_eq!(events(&seen), ["enter"]);
    world.draw_first(SubmitVerdict::NotShown);
    // Off the receiver, in the tree the window does not show yet: the move waits.
    world
        .dnd
        .hover(world.first.id(), Point::new(900.0, 700.0))
        .expect("a session runs");
    assert_eq!(events(&seen), ["enter"], "the move waits for the tree");
    assert_eq!(
        world.dnd.drop_here().expect("a session runs"),
        Some(COPY),
        "the OS resolves the drop from the answer the window gave"
    );
    assert_eq!(
        events(&seen),
        ["enter".to_owned(), format!("dropped {}", COPY.bits())],
        "the receiver whose answer the OS took takes the drop at once"
    );
    assert_eq!(world.dnd.open_offers(), 0, "and the OS is told it is done");
}

fn a_drag_that_leaves_a_window_whose_frame_was_withheld_leaves_its_receivers_at_once() {
    let (seen, first) = receiver(Some(COPY), false);
    let (_unused, second) = receiver(None, false);
    let world = world(&first, &second, OsDragStart::OnLeavingWindow);
    start_foreign(&world);
    world
        .dnd
        .hover(world.first.id(), Point::new(10.0, 10.0))
        .expect("a session runs");
    world.draw_first(SubmitVerdict::NotShown);
    world.dnd.leave();
    assert_eq!(events(&seen), ["enter", "left"]);
}

fn a_build_that_unmounts_the_accepting_receiver_withdraws_its_answer_from_the_os() {
    let (seen, anchor) = receiver(Some(COPY), false);
    let (_unused, second) = receiver(None, false);
    let shown = Rc::new(Cell::new(true));
    let rebuild = Rc::new(RefCell::new(None));
    let first = Removable {
        shown: Rc::clone(&shown),
        rebuild: Rc::clone(&rebuild),
        receiver: anchor,
    };
    let world = world(&first, &second, OsDragStart::OnLeavingWindow);
    world.draw_first(SubmitVerdict::Presented);
    start_foreign(&world);
    world
        .dnd
        .hover(world.first.id(), Point::new(10.0, 10.0))
        .expect("a session runs");
    assert_eq!(events(&seen), ["enter"]);
    assert_eq!(
        world.dnd.cached_feedback(),
        Some(DropFeedback { accept: Some(COPY) })
    );
    shown.set(false);
    rebuild
        .borrow()
        .as_ref()
        .expect("the root is mounted")
        .schedule(flui_foundation::RebuildReason::StateChange);
    world.draw_first(SubmitVerdict::Presented);
    assert_eq!(
        world.dnd.cached_feedback(),
        Some(DropFeedback { accept: None }),
        "the frame whose build unmounted the receiver tells the OS that nothing accepts"
    );
    assert_eq!(
        world.dnd.drop_here().expect("a session runs"),
        None,
        "so the OS refuses the drop"
    );
    assert!(
        !events(&seen)
            .iter()
            .any(|event| event.starts_with("dropped")),
        "{:?}",
        events(&seen)
    );
}

fn a_drag_between_presentations_of_one_runtime_redeems_its_value() {
    let (_first_seen, first) = receiver(None, false);
    let (second_seen, second) = receiver(Some(MOVE), false);
    let world = world(&first, &second, OsDragStart::OnLeavingWindow);
    let session = world.start(
        vec![DragItem::new().with_value(42_i32)],
        AllowedActions::within(MOVE),
    );
    assert_eq!(world.leave_window(&session), MoveOutcome::Escalating);
    assert!(
        world.dnd.is_active(),
        "the session started once the callback was over"
    );
    assert_eq!(
        world.dnd.advertised(),
        Some(MOVE),
        "within_app is advertised"
    );

    world
        .dnd
        .hover(world.second.id(), Point::new(10.0, 10.0))
        .expect("a session runs");
    assert_eq!(*second_seen.scopes.borrow(), [DragScope::Runtime]);
    assert_eq!(
        *second_seen.values.borrow(),
        [Some(42)],
        "the sibling redeems the value"
    );
    assert_eq!(world.dnd.drop_here().expect("a session runs"), Some(MOVE));
    assert_eq!(
        second_seen.events.borrow().last(),
        Some(&format!("dropped {}", MOVE.bits()))
    );
    assert_eq!(
        session.outcome(),
        Some(DragOutcome::Dropped { action: MOVE }),
        "the OS reports the drop to the source"
    );
}

fn a_drag_between_runtimes_delivers_serialized_representations_only() {
    let platform = HeadlessPlatform::new()
        .with_os_drag(OsDragStart::OnLeavingWindow)
        .with_window_placement();
    let dnd = platform.drag_and_drop();
    let (_source_seen, source_root) = receiver(None, false);
    let (target_seen, target_root) = receiver(Some(COPY), true);
    let owner = OwnerHost::new();

    let (window_a, presentation_a) = open(&platform);
    let mut source = runtime_over(&platform, presentation_a, nonce());
    let source_presentation = source.presentation_id();
    mount(&mut source, source_presentation, &source_root);
    let handle = source.drag_handle();
    let source_dispatch = publish(&owner, source, &[(&window_a, source_presentation)]);

    let (window_b, presentation_b) = open(&platform);
    headless(&window_b).simulate_move(Point::new(SECOND_AT, 0.0));
    let mut target = runtime_over(&platform, presentation_b, nonce());
    let target_presentation = target.presentation_id();
    mount(&mut target, target_presentation, &target_root);
    let _target_dispatch = publish(&owner, target, &[(&window_b, target_presentation)]);

    let window = as_platform(&window_a);
    let session = Rc::new(
        handle
            .start(
                DragStart::new(
                    source_presentation,
                    vec![DragItem::new().with_value(7_i32).with_text("hello")],
                    AllowedActions::new(MOVE, COPY),
                )
                .window(Rc::downgrade(&window)),
            )
            .expect("a drag starts"),
    );
    let (moved, outcome) = (Rc::clone(&session), Rc::new(Cell::new(None)));
    let inside = Rc::clone(&outcome);
    source_dispatch[0]
        .test_callback(
            Box::new(move |runtime| {
                runtime.enter(|_| {
                    inside.set(Some(
                        // Over the other runtime's window: outside the source's runtime.
                        moved.pointer_moved(Offset::new(SECOND_AT + 10.0, 10.0), None),
                    ));
                });
            }),
            &Effects,
        )
        .expect("the owner admits the callback");
    assert_eq!(outcome.get(), Some(Ok(MoveOutcome::Escalating)));
    assert!(dnd.is_active());

    dnd.hover(window_b.id(), Point::new(10.0, 10.0))
        .expect("a session runs");
    assert_eq!(*target_seen.scopes.borrow(), [DragScope::OtherRuntime]);
    assert_eq!(
        *target_seen.values.borrow(),
        [None],
        "another runtime redeems no value"
    );
    let fetch = target_seen
        .fetches
        .borrow_mut()
        .pop()
        .expect("asked for the text");
    assert_eq!(
        poll_text(fetch),
        "hello",
        "the serialized representation is what it gets"
    );
    assert_eq!(dnd.drop_here().expect("a session runs"), Some(COPY));
    assert_eq!(target_seen.values.borrow().last(), Some(&None));
    assert_eq!(
        session.outcome(),
        Some(DragOutcome::Dropped { action: COPY })
    );
}

fn a_window_that_cannot_start_the_session_keeps_the_drag_in_its_window() {
    // No OS drag: the platform is built without `with_os_drag`.
    let platform = HeadlessPlatform::new();
    let (window, presentation) = open(&platform);
    let runtime = runtime_over(&platform, presentation, nonce());
    let session = runtime
        .drag_handle()
        .start(
            DragStart::new(
                runtime.presentation_id(),
                vec![DragItem::new().with_text("x")],
                AllowedActions::new(MOVE, COPY),
            )
            .window(Rc::downgrade(&as_platform(&window))),
        )
        .expect("starts in the window");
    let outcome = runtime.enter(|_| {
        session
            .pointer_moved(Offset::new(100_000.0, 10.0), None)
            .expect("live")
    });
    assert_eq!(outcome, MoveOutcome::Refused(NO_OS_DRAG));
    runtime.enter_pending_os_drags();
    assert_eq!(
        session.stage(),
        Ok(flui_interaction::drag::DragStage::InWindow)
    );
}

fn events(seen: &Seen) -> Vec<String> {
    seen.events.borrow().clone()
}

fn a_drag_crosses_into_a_sibling_window_on_its_capture() {
    // Both receivers record into one log, so the order across windows shows.
    let seen = Rc::new(Seen::default());
    let first = receiver_into(&seen, Some(MOVE), false);
    let second = receiver_into(&seen, Some(MOVE), false);
    let world = side_by_side(&first, &second);
    let session = world.start(
        vec![DragItem::new().with_value(42_i32)],
        AllowedActions::within(MOVE),
    );
    let over_second = (SECOND_AT + 10.0, 10.0);

    assert_eq!(
        world.move_to(&session, (10.0, 10.0)),
        MoveOutcome::Tracking(Some(MOVE))
    );
    assert_eq!(
        world.move_to(&session, over_second),
        MoveOutcome::Tracking(Some(MOVE)),
        "the sibling's receiver answers on the source's capture"
    );
    assert_eq!(events(&seen), ["enter", "left", "enter"]);
    assert_eq!(
        *seen.scopes.borrow(),
        [DragScope::Window, DragScope::Runtime]
    );
    assert_eq!(*seen.values.borrow(), [Some(42), Some(42)]);

    // The bare desktop between the windows is no target, and needs no OS session
    // to reach the sibling again.
    assert_eq!(
        world.move_to(&session, (SECOND_AT - 50.0, 10.0)),
        MoveOutcome::Tracking(None)
    );
    assert!(!world.dnd.is_active(), "no OS session for a sibling window");
    assert_eq!(
        session.stage(),
        Ok(flui_interaction::drag::DragStage::InWindow)
    );
    assert_eq!(
        world.move_to(&session, over_second),
        MoveOutcome::Tracking(Some(MOVE))
    );
    assert_eq!(
        world.release_at(&session, over_second),
        Some(DragOutcome::Dropped { action: MOVE })
    );
    assert_eq!(
        events(&seen),
        [
            "enter".to_owned(),
            "left".to_owned(),
            "enter".to_owned(),
            "left".to_owned(),
            "enter".to_owned(),
            format!("dropped {}", MOVE.bits()),
        ]
    );
    assert_eq!(
        seen.values.borrow().last(),
        Some(&Some(42)),
        "the drop redeems the value"
    );
    assert!(!world.dnd.is_active());
}

fn closing_the_source_window_cancels_the_drag_over_its_sibling() {
    let (_first_seen, first) = receiver(None, false);
    let (second_seen, second) = receiver(Some(MOVE), false);
    let world = side_by_side(&first, &second);
    let session = world.start(
        vec![DragItem::new().with_value(1_i32)],
        AllowedActions::within(MOVE),
    );
    assert_eq!(
        world.move_to(&session, (SECOND_AT + 10.0, 10.0)),
        MoveOutcome::Tracking(Some(MOVE))
    );
    world.dispatchers[0]
        .close(&Effects)
        .expect("the owner admits the close");
    assert_eq!(
        events(&second_seen),
        ["enter", "left"],
        "the sibling's receiver hears the drag end"
    );
    assert_eq!(session.outcome(), Some(DragOutcome::Cancelled));
    assert!(!world.dnd.is_active());
}

fn a_hovered_window_that_closes_is_left_at_once() {
    let (_first_seen, first) = receiver(None, false);
    let (second_seen, second) = receiver(Some(MOVE), false);
    let world = side_by_side(&first, &second);
    let session = world.start(
        vec![DragItem::new().with_value(1_i32)],
        AllowedActions::within(MOVE),
    );
    let over_second = (SECOND_AT + 10.0, 10.0);
    assert_eq!(
        world.move_to(&session, over_second),
        MoveOutcome::Tracking(Some(MOVE))
    );
    world.dispatchers[1]
        .close(&Effects)
        .expect("the owner admits the close");
    assert_eq!(
        events(&second_seen),
        ["enter", "left"],
        "left while its tree still stands"
    );
    assert_eq!(
        session.stage(),
        Ok(flui_interaction::drag::DragStage::InWindow),
        "the drag goes on in its own window"
    );
    assert_eq!(
        world.release_at(&session, over_second),
        Some(DragOutcome::Cancelled),
        "nothing takes a drop where the closed window was"
    );
    assert_eq!(events(&second_seen), ["enter", "left"]);
}

fn drags_from_both_windows_cross_independently() {
    let (first_seen, first) = receiver(Some(MOVE), false);
    let (second_seen, second) = receiver(Some(MOVE), false);
    let world = side_by_side(&first, &second);
    let from_first = world.start(
        vec![DragItem::new().with_value(1_i32)],
        AllowedActions::within(MOVE),
    );
    let from_second = world.start_in(
        world.secondary,
        &world.second,
        vec![DragItem::new().with_value(2_i32)],
        AllowedActions::within(MOVE),
    );
    // Each drag runs on its own window's capture, in that window's coordinates.
    assert_eq!(
        world.move_to(&from_first, (SECOND_AT + 10.0, 10.0)),
        MoveOutcome::Tracking(Some(MOVE))
    );
    assert_eq!(
        world.move_to(&from_second, (10.0, 10.0)),
        MoveOutcome::Tracking(Some(MOVE))
    );
    assert_eq!(
        world.move_to(&from_second, (10.0 - SECOND_AT, 10.0)),
        MoveOutcome::Tracking(Some(MOVE))
    );
    assert_eq!(
        world.release_at(&from_first, (SECOND_AT + 10.0, 10.0)),
        Some(DragOutcome::Dropped { action: MOVE })
    );
    assert_eq!(
        world.release_at(&from_second, (10.0 - SECOND_AT, 10.0)),
        Some(DragOutcome::Dropped { action: MOVE })
    );
    let dropped = format!("dropped {}", MOVE.bits());
    assert_eq!(
        events(&second_seen),
        [
            "enter".to_owned(),
            "enter".to_owned(),
            "left".to_owned(),
            dropped.clone()
        ]
    );
    assert_eq!(
        *second_seen.values.borrow(),
        [Some(1), Some(2), Some(1)],
        "the first window's drag drops its own value"
    );
    assert_eq!(*first_seen.scopes.borrow(), [DragScope::Runtime]);
    assert_eq!(events(&first_seen), ["enter".to_owned(), dropped]);
    assert_eq!(*first_seen.values.borrow(), [Some(2), Some(2)]);
    assert!(!world.dnd.is_active());
}

thread_local! {
    /// The requests [`FirstStartPanics`] accepted, held as the OS holds them.
    #[cfg_attr(target_os = "android", allow(clippy::missing_const_for_thread_local, reason = "Const initializer; Android std macro false positive: https://github.com/rust-lang/rust-clippy/issues/13422"))]
    static ACCEPTED: RefCell<Vec<OsDragRequest>> = const { RefCell::new(Vec::new()) };
}

/// A drag source whose first start panics; it accepts every start after it.
#[derive(Default)]
struct FirstStartPanics {
    starts: AtomicUsize,
}

impl PlatformDragSource for FirstStartPanics {
    fn start_timing(&self) -> OsDragStart {
        OsDragStart::OnLeavingWindow
    }

    fn start(&self, request: OsDragRequest) -> Result<(), DragError> {
        assert!(
            self.starts.fetch_add(1, Ordering::SeqCst) > 0,
            "start failed"
        );
        ACCEPTED.with(|accepted| accepted.borrow_mut().push(request));
        Ok(())
    }
}

/// Two drags leave their window and the backend's first start panics: that
/// drag goes back to its window as a refused one does, the start after it
/// still runs, and the panic propagates once both are done.
fn a_start_that_panics_is_a_refusal_and_the_next_still_starts() {
    let platform = HeadlessPlatform::new();
    let (host, _) = open(&platform);
    // A headless window that starts OS drags through the panicking source.
    let window: Rc<dyn PlatformWindow> = Rc::new(
        flui_platform::testing::MockWindow::over(as_platform(&host))
            .with_drag_source(Rc::new(FirstStartPanics::default())),
    );
    let runtime = runtime_over(
        &platform,
        PresentationWindow::new(Rc::clone(&window), None),
        nonce(),
    );
    let start = || {
        runtime
            .drag_handle()
            .start(
                DragStart::new(
                    runtime.presentation_id(),
                    vec![DragItem::new().with_text("x")],
                    AllowedActions::new(MOVE, COPY),
                )
                .window(Rc::downgrade(&window)),
            )
            .expect("starts in the window")
    };
    let (first, second) = (start(), start());
    for session in [&first, &second] {
        let outcome = runtime.enter(|_| {
            session
                .pointer_moved(Offset::new(100_000.0, 10.0), None)
                .expect("live")
        });
        assert_eq!(outcome, MoveOutcome::Escalating);
    }
    let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        runtime.enter_pending_os_drags();
    }))
    .expect_err("the start's panic propagates");
    assert_eq!(
        flui_foundation::panic::payload_text(failure.as_ref()),
        Some("start failed")
    );
    assert_eq!(
        first.stage(),
        Ok(DragStage::InWindow),
        "the panicking start is a refusal"
    );
    assert_eq!(
        second.stage(),
        Ok(DragStage::System),
        "the start after it ran"
    );
    let accepted = ACCEPTED.with(|accepted| std::mem::take(&mut *accepted.borrow_mut()));
    assert_eq!(accepted.len(), 1);
}

/// A drag the first window's platform can lift, and the press it is on.
fn pressed_drag(world: &World) -> (Rc<DragSession>, PressId) {
    let press = IdMint::<PressId>::new().next().expect("a fresh mint");
    let window = as_platform(&world.first);
    let start = DragStart::new(
        world.primary,
        vec![DragItem::new().with_text("carried")],
        AllowedActions::new(COPY, COPY),
    )
    .window(Rc::downgrade(&window))
    .press(press);
    let session = world.handle.start(start).expect("a drag starts");
    (Rc::new(session), press)
}

/// The host that asks for the drag of a press waits for the answer inside its own call: the drag
/// goes with it, and one the owner can only answer later stays in its window for good.
fn a_lift_is_answered_in_the_call_or_not_at_all() {
    let (_seen, first) = receiver(None, false);
    let (_unused, second) = receiver(None, false);
    let world = world(&first, &second, OsDragStart::AtLift);
    let (session, press) = pressed_drag(&world);

    // From inside the application's code, which the owner is running.
    let lifted = Rc::new(Cell::new(None));
    let (inside, dispatcher) = (Rc::clone(&lifted), world.dispatchers[0].clone());
    world.in_callback(move || {
        let answer = dispatcher.lift(press, &Effects);
        inside.set(Some(answer.ok().flatten().is_some()));
    });
    assert_eq!(lifted.get(), Some(false));
    assert_eq!(session.stage(), Ok(DragStage::Armed));

    let request = world.dispatchers[0].lift(press, &Effects);
    let request = request.expect("the owner is free").expect("the drag");
    assert_eq!(session.stage(), Ok(DragStage::System));
    (request.into_parts().on_end)(flui_platform::transfer::drag::OsDragEnd::Cancelled);
    assert_eq!(session.stage(), Ok(DragStage::Concluded));
}

/// While a window's pointer input waits for the tree it shows, its press is not lifted; the next
/// lift is, once the frame is on screen.
///
/// Red-check: ask while the input is held.
/// ```diff
/// src/ui_runtime/input.rs
/// -            if ui_runtime.refuses_input(presentation) || Self::holds_pointer(presentation) {
/// +            if ui_runtime.refuses_input(presentation) {
/// ```
fn a_lift_waits_for_the_tree_on_screen_as_the_input_does() {
    let (_seen, first) = receiver(None, false);
    let (_unused, second) = receiver(None, false);
    let world = world(&first, &second, OsDragStart::AtLift);
    let (session, press) = pressed_drag(&world);
    let lifts = || {
        let answer = world.dispatchers[0].lift(press, &Effects);
        answer.expect("the owner is free").is_some()
    };
    world.draw_first(SubmitVerdict::NotShown);
    assert!(!lifts());
    assert_eq!(session.stage(), Ok(DragStage::Armed));
    world.draw_first(SubmitVerdict::Presented);
    assert!(lifts());
}

#[test]
fn drag_and_drop_reaches_the_runtime() {
    crate::table_test::run_table(
        "drag and drop delivery",
        &[
            (
                "a_lift_is_answered_in_the_call_or_not_at_all",
                a_lift_is_answered_in_the_call_or_not_at_all as fn(),
            ),
            (
                "a_lift_waits_for_the_tree_on_screen_as_the_input_does",
                a_lift_waits_for_the_tree_on_screen_as_the_input_does,
            ),
            (
                "a_start_that_panics_is_a_refusal_and_the_next_still_starts",
                a_start_that_panics_is_a_refusal_and_the_next_still_starts,
            ),
            (
                "a_drag_from_another_application_reaches_the_receiver_under_it",
                a_drag_from_another_application_reaches_the_receiver_under_it,
            ),
            (
                "a_drop_stays_open_at_the_os_until_its_request_resolves",
                a_drop_stays_open_at_the_os_until_its_request_resolves,
            ),
            (
                "a_drop_still_being_taken_ends_with_the_last_window",
                a_drop_still_being_taken_ends_with_the_last_window,
            ),
            (
                "a_drag_over_a_suspended_window_ends_when_it_leaves_or_drops",
                a_drag_over_a_suspended_window_ends_when_it_leaves_or_drops,
            ),
            (
                "a_drop_behind_the_close_of_its_window_is_told_as_failed",
                a_drop_behind_the_close_of_its_window_is_told_as_failed,
            ),
            (
                "a_drag_over_a_window_whose_frame_was_withheld_waits_for_the_frame_that_shows_the_tree",
                a_drag_over_a_window_whose_frame_was_withheld_waits_for_the_frame_that_shows_the_tree,
            ),
            (
                "a_drop_on_a_window_whose_frame_was_withheld_lands_where_the_os_was_told",
                a_drop_on_a_window_whose_frame_was_withheld_lands_where_the_os_was_told,
            ),
            (
                "a_drag_that_leaves_a_window_whose_frame_was_withheld_leaves_its_receivers_at_once",
                a_drag_that_leaves_a_window_whose_frame_was_withheld_leaves_its_receivers_at_once,
            ),
            (
                "a_build_that_unmounts_the_accepting_receiver_withdraws_its_answer_from_the_os",
                a_build_that_unmounts_the_accepting_receiver_withdraws_its_answer_from_the_os,
            ),
            (
                "a_drag_between_presentations_of_one_runtime_redeems_its_value",
                a_drag_between_presentations_of_one_runtime_redeems_its_value,
            ),
            (
                "a_drag_between_runtimes_delivers_serialized_representations_only",
                a_drag_between_runtimes_delivers_serialized_representations_only,
            ),
            (
                "a_window_that_cannot_start_the_session_keeps_the_drag_in_its_window",
                a_window_that_cannot_start_the_session_keeps_the_drag_in_its_window,
            ),
            (
                "a_drag_crosses_into_a_sibling_window_on_its_capture",
                a_drag_crosses_into_a_sibling_window_on_its_capture,
            ),
            (
                "closing_the_source_window_cancels_the_drag_over_its_sibling",
                closing_the_source_window_cancels_the_drag_over_its_sibling,
            ),
            (
                "a_hovered_window_that_closes_is_left_at_once",
                a_hovered_window_that_closes_is_left_at_once,
            ),
            (
                "drags_from_both_windows_cross_independently",
                drags_from_both_windows_cross_independently,
            ),
            (
                "escape_in_hovered_sibling_window_cancels_in_window_drag",
                escape_in_hovered_sibling_window_cancels_in_window_drag,
            ),
        ],
    );
}

fn escape_in_hovered_sibling_window_cancels_in_window_drag() {
    use flui_platform::EventTime;
    use flui_platform::input::keyboard::{Code, Key, KeyEvent, KeyPress, KeyState, NamedKey};

    let (_first_seen, first) = receiver(None, false);
    let (second_seen, second) = receiver(Some(MOVE), false);
    let world = side_by_side(&first, &second);
    let session = world.start(
        vec![DragItem::new().with_value(7_i32)],
        AllowedActions::within(MOVE),
    );
    assert_eq!(
        world.move_to(&session, (SECOND_AT + 10.0, 10.0)),
        MoveOutcome::Tracking(Some(MOVE))
    );
    assert_eq!(events(&second_seen), ["enter"]);

    let escape = PlatformInput::Keyboard(KeyEvent::new(
        KeyState::Down(KeyPress::First),
        Key::Named(NamedKey::Escape),
        Code::Escape,
        EventTime::from_nanos(1),
    ));
    world.dispatchers[1]
        .input(escape, &Effects)
        .expect("escape input admitted");
    assert_eq!(
        session.outcome(),
        Some(DragOutcome::Cancelled),
        "Escape in hovered sibling window must cancel the drag"
    );
    assert_eq!(events(&second_seen), ["enter", "left"]);
}

/// Once the window's GPU device is given up, a drag over its frozen picture is over nothing: the
/// receiver under it leaves, the OS is told that nobody accepts, and a drop fails. The next move
/// after the device returned finds the receiver again (ADR-0602 §4).
#[test]
fn a_drag_over_a_picture_without_a_device_is_over_nothing() {
    use flui_runtime::frame_failure::DeviceRecovery;

    for dropped in [false, true] {
        let (seen, first) = receiver(Some(COPY), false);
        let (_unused, second) = receiver(None, false);
        let world = world(&first, &second, OsDragStart::OnLeavingWindow);
        let recovers = |recovery| {
            world.dispatchers[0]
                .test_callback(
                    Box::new(move |runtime| runtime.note_primary_device_recovery(recovery)),
                    &Effects,
                )
                .expect("the owner admits the callback");
        };
        let hover = |x| {
            world
                .dnd
                .hover(world.first.id(), Point::new(x, 10.0))
                .expect("a session runs");
        };
        let accepted = || world.dnd.cached_feedback().and_then(|told| told.accept);
        start_foreign(&world);
        hover(10.0);
        assert_eq!(
            (events(&seen), accepted()),
            (vec!["enter".into()], Some(COPY))
        );

        recovers(Some(DeviceRecovery::Abandoned { attempts: 3 }));
        assert_eq!(events(&seen), ["enter", "left"], "at the give-up");
        assert_eq!(accepted(), None);
        hover(20.0);
        assert_eq!(events(&seen), ["enter", "left"]);
        if dropped {
            let _ = world.dnd.drop_here();
            assert_eq!(events(&seen), ["enter", "left"], "nobody takes the drop");
            assert_eq!(world.dnd.open_offers(), 0, "and the source hears it ended");
            continue;
        }
        recovers(None);
        hover(30.0);
        assert_eq!(events(&seen), ["enter", "left", "enter"]);
        assert_eq!(accepted(), Some(COPY));
    }
}
