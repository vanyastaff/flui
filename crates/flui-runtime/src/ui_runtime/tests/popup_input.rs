//! A popup's surface shows its page from the frame that commits the page (ADR-0536 §6).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::generation::Generation;
use flui_foundation::geometry::{Offset, Point};
use flui_foundation::trail::Trail;
use flui_foundation::{DataTransferId, IdMint, PopupId, TextDirection};
use flui_interaction::drag::{DragItem, DragOutcome};
use flui_interaction::events::{
    PointerKind, make_cancel_event, make_down_event, make_move_event, make_up_event,
};
use flui_interaction::ids::InputSurface;
use flui_interaction::pointer::HitTestBehavior;
use flui_platform::testing::MockWindow;
use flui_platform::transfer::{
    DataTransferOffer, DragTransport, DropConclusion, DropFeedback, RepresentationDescriptor,
    RepresentationIndex, TransferActions, TransferError, TransferFormat, TransferLimits,
    TransferRequest,
};
use flui_platform::{DragDropEvent, PlatformInput, PlatformWindow};
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::input::PointerButton;
use flui_protocol::input::{
    ActionSequence, InputParams, InputSource, PointerAction, PointerDevice,
};
use flui_protocol::method::InputInject;
use flui_protocol::session::ClientRole;
use flui_rendering::context::PaintContext;
use flui_rendering::layout::{Hooks, Render, RenderConfig, Through};
use flui_rendering::protocol::BoxProtocol;
use flui_view::dev_agent::{AgentWindow, WindowLease};
use flui_view::{BoxedView, Child, ConfiguredView, RenderObjectContext};
use flui_widgets::{
    CommandAppearance, Directionality, DragCommands, Draggable, DropCommands, DropTarget, Listener,
    Positioned, SizedBox, Stack, Text,
};

use super::*;
use crate::sink::{FrameSettlement, SettleOutcome, SubmitVerdict};
use crate::testing::ScriptedSink;

/// Set by a test to have the next question for the popup panic.
#[derive(Clone, Default, PartialEq)]
struct Trip(Rc<Cell<bool>>);

/// Shows its child on the surface of `popup`; panics once where it is asked for it after `trip` was
/// set.
#[derive(RenderConfig, flui_foundation::inspect::Inspect)]
struct RenderPage {
    #[affects(paint)]
    #[inspect(debug)]
    popup: PopupId,
    #[affects(none)]
    #[inspect(skip)]
    trip: Trip,
}

impl Render for RenderPage {
    type Children = Through;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .popup(|page| {
            assert!(!page.trip.0.replace(false), "the popup hook");
            page.popup
        })
        .paint(|page, ctx| ctx.with_popup(page.node.popup, PaintContext::paint_children_in_order));
}

#[derive(Clone)]
struct Page {
    popup: PopupId,
    trip: Trip,
    child: Child,
}

impl ConfiguredView for Page {
    type Protocol = BoxProtocol;
    type Render = RenderPage;

    fn configure(&self, _: &RenderObjectContext<'_>, _: Option<&RenderPage>) -> RenderPage {
        RenderPage {
            popup: self.popup,
            trip: self.trip.clone(),
        }
    }

    flui_view::single_child_view_children!();
}

flui_view::impl_render_view!(Page);

/// A runtime whose window shows two pages of one popup over content of its own.
struct Scene {
    ui_runtime: UiRuntime,
    popup: InputSurface,
    trip: Trip,
    /// The downs and cancels heard by the window's content, the page mounted first and the second.
    downs: [Rc<Cell<usize>>; 3],
    cancels: Rc<Cell<usize>>,
}

impl Scene {
    fn mount() -> Self {
        let id = IdMint::<PopupId>::new().next().expect("an id");
        let trip = Trip::default();
        let downs = <[Rc<Cell<usize>>; 3]>::default();
        let cancels = Rc::<Cell<usize>>::default();
        let heard = |on: usize| {
            let (down, cancel) = (Rc::clone(&downs[on]), Rc::clone(&cancels));
            Listener::new()
                .behavior(HitTestBehavior::Opaque)
                .on_pointer_down(move |_, _| down.set(down.get() + 1))
                .on_pointer_cancel(move |_, _| cancel.set(cancel.get() + 1))
                .child(SizedBox::new(40.0, 40.0))
        };
        let page = |on| Page {
            popup: id,
            trip: trip.clone(),
            child: Child::some(heard(on).into_view()),
        };
        let ui_runtime = UiRuntime::for_test();
        ui_runtime
            .attach_root_widget(&Stack::new(vec![
                BoxedView::new(heard(0)),
                BoxedView::new(page(1)),
                BoxedView::new(page(2)),
            ]))
            .expect("root attaches");
        ui_runtime.synchronize_window_snapshot(
            ui_runtime.presentation_id(),
            flui_platform::WindowExecutionState::Running,
            true,
            true,
        );
        Self {
            ui_runtime,
            popup: InputSurface::Popup(id),
            trip,
            downs,
            cancels,
        }
    }

    fn frame(&self, sink: &mut ScriptedSink) {
        self.ui_runtime
            .mark_needs_full_repaint_for(self.ui_runtime.presentations.primary());
        self.ui_runtime.enter(|runtime| runtime.render_frame(sink));
    }

    fn press(&self, surface: InputSurface) {
        let down = make_down_event(Offset::new(10.0, 10.0), PointerKind::Touch).expect("finite");
        self.ui_runtime.enter(|runtime| {
            runtime.handle_input_on(
                runtime.presentation_id(),
                surface,
                PlatformInput::Pointer(down),
            )
        });
    }

    fn downs(&self) -> [usize; 3] {
        self.downs.each_ref().map(|downs| downs.get())
    }

    fn is_shown(&self) -> bool {
        let presentation = self.ui_runtime.presentations.primary();
        presentation.shows_surface(self.popup)
    }

    /// Settles the frame `sink` took last as presented.
    fn settle(&mut self, sink: &ScriptedSink) -> SettleOutcome {
        let address = flui_foundation::PresentationAddress {
            ui_runtime_id: self.ui_runtime.id(),
            presentation_id: self.ui_runtime.presentation_id(),
        };
        let epoch = *sink.epochs.last().expect("a submitted frame");
        self.ui_runtime.settle_frame(FrameSettlement::new(
            address,
            epoch,
            SubmitVerdict::Presented,
        ))
    }
}

/// A frame withheld from the sink commits no page, so the popup takes no input until one is shown.
/// Of two pages that name one popup the later stands for it, frame after frame, so a press on it is
/// not ended by the next.
#[test]
fn a_popup_shows_its_latest_page_once_a_frame_commits_it() {
    let scene = Scene::mount();
    let mut sink = ScriptedSink::always_presents();
    scene.ui_runtime.defer_first_frame();
    scene.frame(&mut sink);
    assert!(!scene.is_shown(), "nothing is committed yet");
    scene.press(scene.popup);

    scene.ui_runtime.allow_first_frame();
    scene.frame(&mut sink);
    assert_eq!(
        scene.downs(),
        [0, 0, 0],
        "a press before the page is refused"
    );
    scene.press(scene.popup);
    assert_eq!(scene.downs(), [0, 0, 1]);
    scene.frame(&mut sink);
    assert_eq!(scene.cancels.get(), 0);
}

/// A queued frame commits its page as it settles, which no later frame need follow.
#[test]
fn a_queued_page_takes_input_once_its_frame_settles() {
    let mut scene = Scene::mount();
    let mut sink = ScriptedSink::new(|_, _| SubmitVerdict::Queued);
    scene.frame(&mut sink);
    assert!(!scene.is_shown(), "the frame is not shown yet");
    assert_eq!(scene.settle(&sink), SettleOutcome::Applied);
    scene.press(scene.popup);
    assert_eq!(scene.downs(), [0, 0, 1]);
}

/// A `popup` hook that panics as the pages are read leaves the rest of the settlement to run: the
/// press held for it is delivered, the panic resumes after, and the next frame shows the page.
#[test]
fn a_popup_hook_that_panics_costs_the_settlement_nothing_else() {
    let mut scene = Scene::mount();
    let mut sink = ScriptedSink::new(|_, _| SubmitVerdict::Queued);
    scene.frame(&mut sink);
    scene.press(InputSurface::Window);
    assert_eq!(scene.downs(), [0, 0, 0], "held for the frame that commits");

    scene.trip.0.set(true);
    let settle_outcome = flui_foundation::panic::catch(|| scene.settle(&sink));
    assert!(settle_outcome.is_err(), "the hook's panic resumes");
    assert_eq!(scene.downs(), [1, 0, 0], "the held press is delivered");
    assert!(!scene.is_shown());

    scene.frame(&mut ScriptedSink::always_presents());
    assert!(scene.is_shown());
}

/// `scene`'s window, handed to a driver.
fn driven(scene: &Scene) -> (AgentWindow, WindowLease) {
    let id = scene.ui_runtime.presentation_id();
    let window = (scene.ui_runtime.dev_agent_window(id, &Trail::new())).expect("the window");
    let mut asked = window.lease(ClientRole::Driver).expect("room");
    let _report = scene.ui_runtime.drain_commands();
    let lease = asked.try_take().expect("the drain answers");
    (window, lease.expect("the seat is free"))
}

/// Has the driver put a finger down at a point of the page, with nothing drawn between.
fn agent_press(scene: &Scene, (window, lease): &(AgentWindow, WindowLease)) {
    let to = LogicalPoint::new(10.0, 10.0);
    let actions = vec![
        PointerAction::Move {
            to,
            duration_ms: 0,
            pressure: None,
        },
        PointerAction::Down {
            button: PointerButton::Primary,
            pressure: None,
        },
    ];
    let finger = InputSource::Pointer {
        id: "finger".to_owned(),
        device: PointerDevice::Touch,
        actions,
    };
    let params = InputParams::new(window.id(), ActionSequence::new(vec![finger]));
    let answer = lease.call::<InputInject>(params).expect("room");
    let _report = scene.ui_runtime.drain_commands();
    let now = web_time::Instant::now();
    for boundary in 0..3 {
        let now = now + std::time::Duration::from_millis(20 * boundary);
        (scene.ui_runtime).enter(|runtime| runtime.advance_agent_input(now));
    }
    drop(answer);
}

/// A page no frame has shown has no surface, so an agent's press there is the window's, as a
/// system's is. It is held for the frame and not lost.
///
/// Red-check: aim at a page of the tree that the window does not show.
/// ```diff
/// src/ui_runtime/agent_input.rs
/// -            .filter(|&(popup, _)| state.shows_surface(InputSurface::Popup(popup))),
/// +            .filter(|_| true),
/// ```
#[test]
fn an_agent_presses_the_window_where_a_page_is_not_shown_yet() {
    let mut scene = Scene::mount();
    let agent = driven(&scene);
    let mut sink = ScriptedSink::new(|_, _| SubmitVerdict::Queued);
    scene.frame(&mut sink);
    assert!(!scene.is_shown(), "premise");
    agent_press(&scene, &agent);
    assert_eq!(scene.settle(&sink), SettleOutcome::Applied);
    assert_eq!(scene.downs(), [1, 0, 0]);
}

/// A render object that panics as it is asked where the page stands costs no input: the contact an
/// agent held there is let go with its lease, a system's is cancelled, and the panic goes on after.
///
/// Red-check: let the panic of the page's corner out before the input goes on.
/// ```diff
/// src/ui_runtime/agent_input.rs
/// -            let now = first.contain(|| state.pipeline().with(|tree| tree.popup_corner(popup)));
/// +            let now = Some(state.pipeline().with(|tree| tree.popup_corner(popup)));
/// ```
#[test]
fn a_page_that_panics_for_its_corner_keeps_no_contact() {
    let scene = Scene::mount();
    let agent = driven(&scene);
    scene.frame(&mut ScriptedSink::always_presents());
    agent_press(&scene, &agent);
    scene.frame(&mut ScriptedSink::always_presents());
    assert_eq!(scene.downs(), [0, 0, 1], "premise");
    let (_window, lease) = agent;
    scene.trip.0.set(true);
    lease.end();
    let ended = flui_foundation::panic::catch(|| scene.ui_runtime.drain_commands());
    assert!(!scene.trip.0.get(), "the hook was asked");
    assert_eq!(scene.cancels.get(), 1);
    assert!(ended.is_err(), "the hook's panic resumes");

    scene.press(scene.popup);
    assert_eq!(scene.downs(), [0, 0, 2]);
    scene.trip.0.set(true);
    let cancelled = flui_foundation::panic::catch(|| {
        scene.ui_runtime.enter(|runtime| {
            runtime.handle_input_on(
                runtime.presentation_id(),
                scene.popup,
                PlatformInput::Pointer(make_cancel_event(PointerKind::Touch)),
            )
        });
    });
    assert_eq!(scene.cancels.get(), 2);
    assert!(cancelled.is_err(), "the hook's panic resumes");
}

/// What the source of an OS drag was told of its drops.
#[derive(Default)]
struct Concluded(RefCell<Vec<DropConclusion>>);

impl DragTransport for Concluded {
    fn request(
        &self,
        id: DataTransferId,
        _: RepresentationIndex,
        _: TransferLimits,
    ) -> TransferRequest {
        TransferRequest::ready(Err(TransferError::StaleOffer(id)))
    }

    fn update_drop_feedback(&self, _: DataTransferId, _: DropFeedback) {}

    fn conclude_drop(&self, _: DataTransferId, conclusion: DropConclusion) {
        self.0.borrow_mut().push(conclusion);
    }
}

/// An OS drag a host reports on a popup, where it belongs to the window at a point of the window,
/// reaches no target of the window at the popup's point: it is not entered, and a drop ends failed,
/// so its source is not left waiting.
///
/// Red-check: route it to the window as a key is.
/// ```diff
/// src/ui_runtime/input.rs
/// -        if matches!(
/// -            (surface, &input),
/// -            (InputSurface::Popup(_), PlatformInput::DragDrop(_))
/// -        ) {
/// +        if false {
/// ```
#[test]
fn a_drag_reported_on_a_popup_is_refused() {
    let source = Rc::new(Concluded::default());
    let ui_runtime = UiRuntime::try_new(
        test_window(),
        1.0,
        crate::runtime_services::RuntimeHostServices::new(
            Arc::new(|| {}),
            Arc::new(AtomicBool::new(false)),
            &flui_painting::FontCollection::new(),
            flui_scheduler::ClockSource::Platform,
        )
        .with_data_transfer(Rc::clone(&source) as Rc<dyn DragTransport>),
    )
    .expect("runtime");
    let asked = Rc::<Cell<usize>>::default();
    let count = Rc::clone(&asked);
    let target = DropTarget::try_new(
        DropCommands::new(CommandAppearance::new("Paste", Text::new("v"))),
        move |_| {
            count.set(count.get() + 1);
            Some(TransferActions::COPY)
        },
        |_| SizedBox::new(40.0, 40.0).into_view().boxed(),
    )
    .expect("a labelled command");
    let root = Directionality::new(TextDirection::Ltr, target);
    ui_runtime.attach_root_widget(&root).expect("root attaches");
    let presentation = ui_runtime.presentation_id();
    ui_runtime.synchronize_window_snapshot(
        presentation,
        flui_platform::WindowExecutionState::Running,
        true,
        true,
    );
    let mut sink = ScriptedSink::always_presents();
    ui_runtime.enter(|runtime| runtime.render_frame(&mut sink));

    let id = DataTransferId::new_gen(0, Generation::FIRST);
    let position = Point::new(10.0, 10.0);
    let entered = || {
        let text = RepresentationDescriptor {
            format: TransferFormat::Text,
            declared_len: None,
        };
        DragDropEvent::Entered {
            offer: DataTransferOffer::new(id, Arc::from(vec![text])),
            allowed: TransferActions::COPY,
            position: Some(position),
        }
    };
    let report = |surface, event| {
        let input = PlatformInput::DragDrop(event);
        ui_runtime.enter(|runtime| runtime.handle_input_on(presentation, surface, input))
    };
    let popup = InputSurface::Popup(IdMint::<PopupId>::new().next().expect("an id"));
    assert!(!report(popup, entered()));
    assert_eq!(asked.get(), 0, "no target of the window is there");
    report(InputSurface::Window, entered());
    assert!(asked.get() > 0, "the drag is the window's");
    let dropped = DragDropEvent::Dropped {
        id,
        action: TransferActions::COPY,
        position: Some(position),
    };
    assert!(!report(popup, dropped));
    assert_eq!(*source.0.borrow(), [DropConclusion::Failed]);
}

/// What stands above the box a [`Board`] target builds, in the target.
const ABOVE: f64 = 2.0;
/// Where the page of [`Board`] stands: across the window's right edge.
const PAGE: Point<f64> = Point::new(780.0, 100.0);

/// The name of the target a drop landed on, and where in it.
type Landed = (&'static str, Offset<f64>);

/// A window of 800 by 600, held for the drag to ask its size, with a target at its corner and one
/// under the page of a popup that reaches past
/// its edge and holds a draggable and a target of its own.
struct Board {
    _window: Rc<dyn PlatformWindow>,
    ui_runtime: UiRuntime,
    popup: InputSurface,
    /// The drops, in their order.
    drops: Rc<RefCell<Vec<Landed>>>,
    /// How each drag that began on the page ended.
    ended: Rc<RefCell<Vec<DragOutcome>>>,
}

impl Board {
    fn mount() -> Self {
        let id = IdMint::<PopupId>::new().next().expect("an id");
        let drops = Rc::<RefCell<Vec<Landed>>>::default();
        let ended = Rc::<RefCell<Vec<DragOutcome>>>::default();
        let at = |left, top, child: BoxedView| {
            Positioned::new(child)
                .left(left)
                .top(top)
                .into_view()
                .boxed()
        };
        let target = |name: &'static str| {
            let drops = Rc::clone(&drops);
            DropTarget::try_new(
                DropCommands::new(CommandAppearance::new(
                    format!("Paste into {name}"),
                    Text::new("v"),
                )),
                |_| Some(TransferActions::COPY),
                |_| SizedBox::new(40.0, 40.0).into_view().boxed(),
            )
            .expect("a labelled command")
            .target(name)
            .on_drop(move |_, _, at, _| drops.borrow_mut().push((name, at.local)))
            .into_view()
            .boxed()
        };
        let told = Rc::clone(&ended);
        let card = Draggable::try_new(
            DragCommands::new(CommandAppearance::new("Cut", Text::new("x"))),
            || vec![DragItem::new().with_text("card")],
            Listener::new()
                .behavior(HitTestBehavior::Opaque)
                .child(SizedBox::new(40.0, 40.0)),
        )
        .expect("a labelled command")
        .on_drag_end(move |_, outcome| told.borrow_mut().push(outcome))
        .into_view()
        .boxed();
        let content = Stack::new(vec![
            at(0.0, 0.0, card),
            at(50.0, 50.0, target("the page's target")),
        ]);
        let page = Page {
            popup: id,
            trip: Trip::default(),
            child: Child::some(SizedBox::new(100.0, 100.0).child(content).into_view()),
        };
        let window: Rc<dyn PlatformWindow> =
            Rc::new(MockWindow::new().focused(true).with_size(800.0, 600.0));
        let ui_runtime = UiRuntime::for_test_with_window(Rc::clone(&window));
        let root = Stack::new(vec![
            at(0.0, 0.0, target("the window's target")),
            at(PAGE.x - 20.0, PAGE.y + 40.0, target("the covered target")),
            at(PAGE.x, PAGE.y, BoxedView::new(page)),
        ]);
        ui_runtime
            .attach_root_widget(&Directionality::new(TextDirection::Ltr, root))
            .expect("root attaches");
        ui_runtime.synchronize_window_snapshot(
            ui_runtime.presentation_id(),
            flui_platform::WindowExecutionState::Running,
            true,
            true,
        );
        let mut sink = ScriptedSink::always_presents();
        ui_runtime.enter(|runtime| runtime.render_frame(&mut sink));
        Self {
            _window: window,
            ui_runtime,
            popup: InputSurface::Popup(id),
            drops,
            ended,
        }
    }

    fn report(&self, surface: InputSurface, input: PlatformInput) {
        self.ui_runtime.enter(|runtime| {
            runtime.handle_input_on(runtime.presentation_id(), surface, input);
        });
        let mut sink = ScriptedSink::always_presents();
        self.ui_runtime
            .enter(|runtime| runtime.render_frame(&mut sink));
    }

    /// The card pressed on the page and let go at `to`, both points of the popup's surface.
    fn drag_the_card(&self, to: Offset<f64>) {
        let mouse = PointerKind::Mouse;
        let moved = |at| make_move_event(at, mouse).expect("finite");
        for event in [
            make_down_event(Offset::new(10.0, 10.0), mouse).expect("finite"),
            moved(Offset::new(30.0, 30.0)),
            moved(to),
            make_up_event(to, mouse).expect("finite"),
        ] {
            self.report(self.popup, PlatformInput::Pointer(event));
        }
    }
}

/// An OS drag over the page of a popup is reported to the window at a point of its content, past
/// its edge as well, and finds the target the page shows there, none the page covers; beside it, the
/// window's.
///
/// Red-check: hit-test the window's tree alone in `drag_hit_test`.
/// ```diff
/// src/ui_runtime/input.rs
/// -        let shown = presentation
/// -            .renderer()
/// -            .hit_test_with_popups(&mut result, position, query);
/// +        let shown = presentation.renderer().hit_test(&mut result, position, query);
/// ```
#[test]
fn an_os_drag_over_a_popup_finds_the_target_on_its_page() {
    let board = Board::mount();
    let text = RepresentationDescriptor {
        format: TransferFormat::Text,
        declared_len: None,
    };
    let points = [
        Point::new(PAGE.x + 60.0, PAGE.y + 65.0),
        // An empty part of the page, over a target of the window.
        Point::new(PAGE.x + 5.0, PAGE.y + 60.0),
        Point::new(5.0, 6.0),
    ];
    for (slot, at) in (0..).zip(points) {
        let id = DataTransferId::new_gen(slot, Generation::FIRST);
        let entered = DragDropEvent::Entered {
            offer: DataTransferOffer::new(id, Arc::from(vec![text.clone()])),
            allowed: TransferActions::COPY,
            position: Some(at),
        };
        let dropped = DragDropEvent::Dropped {
            id,
            action: TransferActions::COPY,
            position: Some(at),
        };
        for event in [entered, dropped] {
            board.report(InputSurface::Window, PlatformInput::DragDrop(event));
        }
    }
    assert_eq!(
        *board.drops.borrow(),
        [
            ("the page's target", Offset::new(10.0, 15.0 - ABOVE)),
            ("the window's target", Offset::new(5.0, 6.0 - ABOVE)),
        ]
    );
}

/// A drag begun on the page of a popup, whose contact is reported in the popup's own coordinates,
/// drops on what the pointer is over: a target of the page past the window's edge, and one of the
/// window.
///
/// Red-check: hand the session the contact's point as it was reported, and the first drop finds no
/// target.
/// ```diff
/// /crates/flui-widgets/src/interaction/draggable.rs
/// -            (Some(pipeline), Some(node)) => surface_point_in_window(&pipeline, node, at)?,
/// ```
/// Red-check: have `locate` ask no hit test past the edge, and the drag is over nothing.
/// ```diff
/// /crates/flui-interaction/src/drag/owner.rs
/// -            Ok(true) => return here,
/// +            Ok(true) => {}
/// ```
#[test]
fn a_drag_begun_on_a_popup_drops_where_the_pointer_is() {
    let board = Board::mount();
    board.drag_the_card(Offset::new(60.0, 65.0));
    board.drag_the_card(Offset::new(5.0 - PAGE.x, 6.0 - PAGE.y));
    assert_eq!(
        *board.drops.borrow(),
        [
            ("the page's target", Offset::new(10.0, 15.0 - ABOVE)),
            ("the window's target", Offset::new(5.0, 6.0 - ABOVE)),
        ]
    );
    let dropped = DragOutcome::Dropped {
        action: TransferActions::COPY,
    };
    assert_eq!(*board.ended.borrow(), [dropped, dropped]);
}
