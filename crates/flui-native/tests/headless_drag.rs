//! The headless backend's OS drag session (ADR-0211): the action a drop
//! delivers, a test that drives the double out of order, and how the double
//! holds the provider a FLUI drag serves its representations from.

use std::cell::{Cell, RefCell};
use std::num::NonZeroU64;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use flui_foundation::geometry::Point;
use flui_foundation::{DataTransferId, DragSessionId, IdMint, UiRuntimeId};
use flui_native::testing::{HeadlessDragAndDrop, HeadlessPlatform};
use flui_native::{HostWindow, Platform as _};
use flui_platform::DragDropEvent;
use flui_platform::WindowOptions;
use flui_platform::input::pointer::PressId;
use flui_platform::transfer::data::{
    DragTransport, DropConclusion, DropFeedback, RepresentationDescriptor, RepresentationIndex,
    TransferActions, TransferError, TransferFormat, TransferLimits, TransferPayload,
    TransferRequest,
};
use flui_platform::transfer::drag::{
    DragError, DragSessionKey, OsDragEnd, OsDragProvider, OsDragRequest, OsDragStart, OsDragTerms,
    ProcessNonce,
};
use flui_platform::{DispatchEventResult, PlatformInput};

const COPY: TransferActions = TransferActions::COPY;
const MOVE: TransferActions = TransferActions::MOVE;
const LINK: TransferActions = TransferActions::LINK;

/// The OS side of a drag, a window under it whose target answers `accept`,
/// and what that window saw.
struct Desktop {
    dnd: HeadlessDragAndDrop,
    transfer: Rc<dyn DragTransport>,
    window: Rc<dyn HostWindow>,
    seen: Rc<RefCell<Vec<DragDropEvent>>>,
    /// How the last drag [`Desktop::start`]ed ended, as its source was told.
    ended: Rc<Cell<Option<OsDragEnd>>>,
    owner: flui_native::OwnerPlatform,
}

fn desktop(accept: Option<TransferActions>) -> Desktop {
    let platform = HeadlessPlatform::new().with_os_drag(OsDragStart::OnLeavingWindow);
    let dnd = platform.drag_and_drop();
    let saved = Rc::new(RefCell::new(None));
    let installed = Rc::clone(&saved);
    Box::new(platform)
        .run(crate::app::on_ready(move |owner| {
            *installed.borrow_mut() = Some(owner);
            Ok(())
        }))
        .expect("headless owner");
    let owner: flui_native::OwnerPlatform = saved.borrow_mut().take().expect("started owner");
    let transfer = owner.data_transfer();
    let handler = flui_testing::window_handler::RecordingWindowHandler::new();
    let window = owner
        .open_window(WindowOptions::default(), handler.clone())
        .expect("open")
        .try_ready()
        .expect("ready");
    let seen = Rc::new(RefCell::new(Vec::new()));
    let (target, answering) = (Rc::clone(&seen), Rc::clone(&transfer));
    handler.react_to_input(move |input| {
        if let PlatformInput::DragDrop(event) = input {
            let hovered = match &event {
                DragDropEvent::Entered { offer, .. } => Some(offer.id()),
                DragDropEvent::Moved { id, .. } => Some(*id),
                _ => None,
            };
            if let Some(id) = hovered {
                answering.update_drop_feedback(id, DropFeedback { accept });
            }
            target.borrow_mut().push(event);
        }
        DispatchEventResult::default()
    });
    Desktop {
        dnd,
        transfer,
        window,
        seen,
        ended: Rc::default(),
        owner,
    }
}

impl Desktop {
    fn hover(&self) {
        self.dnd
            .hover(self.window.id(), Point::new(10.0, 10.0))
            .expect("a session runs");
    }

    /// The offer the window entered last.
    fn offer(&self) -> DataTransferId {
        self.seen
            .borrow()
            .iter()
            .rev()
            .find_map(|event| match event {
                DragDropEvent::Entered { offer, .. } => Some(offer.id()),
                _ => None,
            })
            .expect("the window was entered")
    }

    fn request(&self, id: DataTransferId) -> Result<TransferPayload, TransferError> {
        resolved(
            self.transfer
                .request(id, RepresentationIndex(0), TransferLimits::default()),
        )
    }

    /// Start a FLUI drag from the window, serving its one text representation
    /// from `provider`.
    fn start(&self, provider: OsDragProvider) {
        self.start_pressed(provider, None)
            .expect("the session starts");
    }

    /// [`Self::start`], begun by the press sequence `press`.
    fn start_pressed(
        &self,
        provider: OsDragProvider,
        press: Option<PressId>,
    ) -> Result<(), DragError> {
        let source = self
            .window
            .drag_source()
            .expect("the window has a drag source");
        let session = IdMint::<DragSessionId>::new().next().expect("fresh mint");
        let terms = OsDragTerms::try_new(
            DragSessionKey::new(
                ProcessNonce::from_raw(NonZeroU64::MIN),
                UiRuntimeId::new(1),
                session,
            ),
            vec![RepresentationDescriptor {
                format: TransferFormat::Text,
                declared_len: None,
            }],
            COPY,
        )
        .expect("one text representation under COPY");
        self.ended.set(None);
        let ended = Rc::clone(&self.ended);
        let on_end = Box::new(move |end| ended.set(Some(end)));
        source.start(OsDragRequest::new(terms, press, provider, on_end))
    }

    /// Inject a primary-button `Down` or `Up` of pointer 3 in the press
    /// sequence `press` into the window.
    fn press(&self, down: bool, press: PressId) {
        use flui_foundation::geometry::Point as At;
        use flui_platform::EventTime;
        use flui_platform::input::pointer::{
            PointerButton, PointerButtons, PointerEvent, PointerId, PointerKind, PointerPosition,
            PointerPress, PointerRelease, PointerSample, PointerSource,
        };
        let mouse = PointerSource::new(PointerId::try_from(3_u64).expect("id"), PointerKind::Mouse);
        let at = PointerSample::new(
            EventTime::from_nanos(10),
            PointerPosition::try_new(At::new(1.0, 1.0)).expect("finite"),
        );
        let event = if down {
            PointerEvent::Down(
                PointerPress::new(mouse, PointerButton::PRIMARY, PointerButtons::NONE, at)
                    .with_press(press),
            )
        } else {
            PointerEvent::Up(
                PointerRelease::new(mouse, PointerButton::PRIMARY, PointerButtons::NONE, at)
                    .with_press(press),
            )
        };
        (&*self.window as &dyn std::any::Any)
            .downcast_ref::<flui_native::testing::HeadlessHostWindow>()
            .expect("a headless window")
            .inject_event(PlatformInput::Pointer(event));
    }
}

/// The double refuses a request begun by a press the window no longer holds,
/// as a Win32 window does, and starts one whose press it holds. Red-check:
/// start without reading the press.
/// ```diff
/// src/drag/headless.rs
/// -if request.press().is_some_and(|press| !self.held.holds(press)) {
/// +if false {
/// ```
fn a_request_from_a_press_the_window_does_not_hold_is_refused() {
    let desktop = desktop(Some(COPY));
    let mint = IdMint::<PressId>::new();
    let (first, second) = (
        mint.next().expect("fresh mint"),
        mint.next().expect("fresh mint"),
    );
    let serve = || -> OsDragProvider { Box::new(|_| Ok(TransferPayload::Text("x".to_owned()))) };
    desktop.press(true, first);
    desktop.press(false, first);
    desktop.press(true, second);
    assert_eq!(
        desktop.start_pressed(serve(), Some(first)),
        Err(DragError::Unsupported(flui_platform::Unsupported::new(
            flui_platform::UnsupportedReason::Unavailable
        ))),
        "the ended press starts nothing, though the pointer is pressed again"
    );
    assert_eq!(
        desktop.start_pressed(serve(), Some(second)),
        Ok(()),
        "the press the window holds starts its session"
    );
}

fn resolved(request: TransferRequest) -> Result<TransferPayload, TransferError> {
    let mut request = std::pin::pin!(request);
    match std::future::Future::poll(request.as_mut(), &mut Context::from_waker(Waker::noop())) {
        Poll::Ready(result) => result,
        Poll::Pending => panic!("the double answers at once"),
    }
}

fn text(text: &str) -> Vec<(TransferFormat, TransferPayload)> {
    vec![(TransferFormat::Text, TransferPayload::Text(text.to_owned()))]
}

/// A drop takes one action, as the OS reports one effect: what the target
/// accepts among what the source permits, copy before move before link.
fn a_drop_takes_one_action_the_source_permits() {
    for (allowed, accept, taken) in [
        (COPY | MOVE, Some(COPY | MOVE), Some(COPY)),
        (MOVE | LINK, Some(COPY | MOVE | LINK), Some(MOVE)),
        (COPY | LINK, Some(LINK), Some(LINK)),
        (COPY, Some(MOVE), None),
        (COPY | MOVE, None, None),
    ] {
        let desktop = desktop(accept);
        desktop
            .dnd
            .start_foreign(text("dropped"), allowed)
            .expect("no session runs yet");
        desktop.hover();
        assert_eq!(
            desktop.dnd.drop_here(),
            Ok(taken),
            "{accept:?} within {allowed:?}"
        );
        let delivered = desktop.seen.borrow().last().map(|event| match event {
            DragDropEvent::Dropped { action, .. } => Some(*action),
            _ => None,
        });
        assert_eq!(delivered, Some(taken), "the window is told the same action");
        assert_eq!(
            desktop.dnd.is_active(),
            taken.is_some(),
            "a dropped session runs until the target is done with it"
        );
    }
}

/// A source hears how its drop ended once the target is done with it, and of the action
/// only where the target has the data.
fn a_source_is_told_what_became_of_its_drop() {
    for (conclusion, end) in [
        (DropConclusion::Taken, OsDragEnd::Dropped(COPY)),
        (DropConclusion::Failed, OsDragEnd::Cancelled),
    ] {
        let desktop = desktop(Some(COPY));
        desktop.start(Box::new(|_| Ok(TransferPayload::Text("served".to_owned()))));
        desktop.hover();
        let offer = desktop.offer();
        assert_eq!(desktop.dnd.drop_here(), Ok(Some(COPY)));
        assert_eq!(desktop.ended.get(), None, "the target is not done with it");
        assert_eq!(desktop.dnd.drop_here(), Err(DragError::SessionClosed));
        desktop.transfer.conclude_drop(offer, conclusion);
        assert_eq!(desktop.ended.get(), Some(end));
        assert!(!desktop.dnd.is_active());
    }
}

/// A test that drives the double out of order gets an error, never a panic,
/// and the session already running is untouched.
fn driving_the_double_out_of_order_is_an_error() {
    let desktop = desktop(Some(COPY));
    assert_eq!(
        desktop.dnd.hover(desktop.window.id(), Point::new(1.0, 1.0)),
        Err(DragError::SessionClosed)
    );
    assert_eq!(desktop.dnd.drop_here(), Err(DragError::SessionClosed));
    desktop
        .dnd
        .start_foreign(text("first"), COPY)
        .expect("no session runs yet");
    assert_eq!(
        desktop.dnd.start_foreign(text("second"), MOVE),
        Err(DragError::Unsupported(flui_platform::Unsupported::new(
            flui_platform::UnsupportedReason::Unavailable
        ))),
        "the OS runs one session at a time"
    );
    assert_eq!(
        desktop.dnd.advertised(),
        Some(COPY),
        "the first session runs on"
    );
    assert_eq!(
        desktop.dnd.drop_here(),
        Ok(None),
        "a release over no window cancels the drag"
    );
    assert!(!desktop.dnd.is_active());
}

/// A provider that panics fails the request it was serving, as a native
/// source fails it, and still serves the next one.
fn a_provider_that_panics_fails_its_request_and_serves_the_next() {
    let desktop = desktop(Some(COPY));
    let mut calls = 0;
    desktop.start(Box::new(move |_| {
        calls += 1;
        assert!(calls > 1, "the provider's first call fails");
        Ok(TransferPayload::Text("served".to_owned()))
    }));
    desktop.hover();
    let offer = desktop.offer();
    let failed = desktop.request(offer);
    assert!(
        matches!(failed, Err(TransferError::SourceGone)),
        "the failing call fails its request: {failed:?}"
    );
    let served = desktop.request(offer);
    assert!(
        matches!(&served, Ok(TransferPayload::Text(text)) if text == "served"),
        "the provider serves on: {served:?}"
    );
}

/// The target concluding a drop releases the provider's last owner: its
/// captures retire with no lock of the double held, so they may call it.
fn a_concluded_drop_retires_its_provider_outside_the_double() {
    struct Reentrant {
        dnd: HeadlessDragAndDrop,
        seen: std::sync::mpsc::Sender<usize>,
    }
    impl Drop for Reentrant {
        fn drop(&mut self) {
            let _ = self.seen.send(self.dnd.open_offers());
        }
    }
    let (sender, open_at_retirement) = std::sync::mpsc::channel();
    // A deadlock would hang this thread, not the table.
    std::thread::spawn(move || {
        let desktop = desktop(Some(COPY));
        let capture = Reentrant {
            dnd: desktop.dnd.clone(),
            seen: sender,
        };
        desktop.start(Box::new(move |_| {
            let _ = &capture;
            Ok(TransferPayload::Text("served".to_owned()))
        }));
        desktop.hover();
        let offer = desktop.offer();
        assert_eq!(desktop.dnd.drop_here(), Ok(Some(COPY)));
        assert_eq!(
            desktop.dnd.open_offers(),
            1,
            "open until the target concludes"
        );
        desktop.transfer.conclude_drop(offer, DropConclusion::Taken);
    });
    assert_eq!(
        open_at_retirement.recv_timeout(Duration::from_secs(20)),
        Ok(0),
        "the provider's captures retire once the drop concluded, outside the double's lock"
    );
}

fn concluding_a_hovering_offer_clears_hover_and_prevents_stale_drop() {
    let desktop = desktop(Some(COPY));
    desktop.start(Box::new(|_| {
        Ok(TransferPayload::Text("payload".to_owned()))
    }));
    desktop.hover();
    let offer = desktop.offer();
    desktop.seen.borrow_mut().clear();

    desktop
        .transfer
        .conclude_drop(offer, DropConclusion::Failed);
    // Late feedback on the retired offer must be ignored.
    desktop
        .transfer
        .update_drop_feedback(offer, DropFeedback { accept: Some(COPY) });

    desktop
        .dnd
        .hover(desktop.window.id(), Point::new(20.0, 20.0))
        .expect("session stays active until drop/cancel");
    assert!(
        desktop.seen.borrow().is_empty(),
        "hovering after conclude_drop must emit no events for the retired offer: {:?}",
        desktop.seen.borrow()
    );
    assert_eq!(
        desktop.dnd.drop_here(),
        Ok(None),
        "dropping after concluding a hovering offer must cancel instead of dropping the retired offer"
    );
    assert!(
        desktop.seen.borrow().is_empty(),
        "cancelling after conclude_drop must emit neither Dropped nor Exited for the retired offer: {:?}",
        desktop.seen.borrow()
    );
    assert!(
        !desktop.dnd.is_active(),
        "cancelled drag session must end cleanly without wedging"
    );

    // Also verify moving to a second window after concluding a hovering offer emits no Exited
    // for the retired offer on the first window.
    let second = desktop
        .owner
        .open_window(
            WindowOptions::default(),
            flui_testing::window_handler::RecordingWindowHandler::new(),
        )
        .expect("second window")
        .try_ready()
        .expect("ready");
    desktop.start(Box::new(|_| {
        Ok(TransferPayload::Text("payload".to_owned()))
    }));
    desktop.hover();
    let second_offer = desktop.offer();
    desktop.seen.borrow_mut().clear();
    desktop
        .transfer
        .conclude_drop(second_offer, DropConclusion::Failed);
    desktop
        .dnd
        .hover(second.id(), Point::new(5.0, 5.0))
        .expect("hover second window");
    assert!(
        desktop.seen.borrow().is_empty(),
        "leaving a concluded offer for another window must emit no Exited on the first window: {:?}",
        desktop.seen.borrow()
    );
    desktop.dnd.cancel();
}

#[test]
fn headless_drag_contracts() {
    crate::run_table(
        "headless_drag_contracts",
        &[
            (
                "a_source_is_told_what_became_of_its_drop",
                a_source_is_told_what_became_of_its_drop,
            ),
            (
                "a_drop_takes_one_action_the_source_permits",
                a_drop_takes_one_action_the_source_permits,
            ),
            (
                "driving_the_double_out_of_order_is_an_error",
                driving_the_double_out_of_order_is_an_error,
            ),
            (
                "a_provider_that_panics_fails_its_request_and_serves_the_next",
                a_provider_that_panics_fails_its_request_and_serves_the_next,
            ),
            (
                "a_concluded_drop_retires_its_provider_outside_the_double",
                a_concluded_drop_retires_its_provider_outside_the_double,
            ),
            (
                "a_request_from_a_press_the_window_does_not_hold_is_refused",
                a_request_from_a_press_the_window_does_not_hold_is_refused,
            ),
            (
                "concluding_a_hovering_offer_clears_hover_and_prevents_stale_drop",
                concluding_a_hovering_offer_clears_hover_and_prevents_stale_drop,
            ),
        ],
    );
}
