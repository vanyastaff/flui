//! Drag-and-drop sessions (ADR-0211): in-window drags, escalation to the OS, delivery to
//! receivers and the identity that keeps a drag's value in its own runtime.

use std::cell::{Cell, RefCell};
use std::num::NonZeroU64;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use flui_foundation::DataTransferId;
use flui_foundation::geometry::{Offset, Point};
use flui_foundation::{DragSessionId, IdMint, ManualClock, PresentationId, RenderId, UiRuntimeId};
use flui_interaction::drag::{
    AllowedActions, Autoscroll, DragError, DragFetch, DragHandle, DragItem, DragObserver,
    DragOutcome, DragOwner, DragPoint, DragReach, DragScope, DragSession, DragStage, DragStart,
    DragView, DropReceiver, DropReceiverSlot, MoveOutcome, PendingOsDrag, ProcessNonce,
    SpringLoading,
};
use flui_interaction::events::{
    PointerKind, make_down_event_for_id, make_move_event_for_id, make_up_event_for_id,
};
use flui_interaction::{
    binding::GestureBinding,
    events::PointerEvent,
    gesture::{
        GestureRecognizer as _, MultiDragAxis, MultiDragGestureRecognizer, TapGestureRecognizer,
    },
    ids::PointerId,
    pointer::{
        HitMetadata, HitTestEntry, HitTestHandle, HitTestProbe, HitTestResult,
        InteractionDispatchError, InteractionDispatchHandle, InteractionLane, LocalPayloadTarget,
        PointerDispatch,
    },
};
use flui_platform::input::pointer::PressId;
use flui_platform::input::pointer::{PenTool, PointerSource};
use flui_platform::transfer::data::{
    DataTransferOffer, DragTransport, DropConclusion, DropFeedback, Mime, RepresentationIndex,
    TransferActions, TransferCompleter, TransferError, TransferFormat, TransferLimits,
    TransferPayload, TransferRequest,
};
use flui_platform::transfer::drag::{
    DragRequestError, OsDragEnd, OsDragParts, OsDragRequest, OsDragStart, PlatformDragSource,
};
use flui_platform::{
    DragDropEvent, EventTime, PlatformWindow, Unsupported, UnsupportedReason, WindowId,
};

/// A drag the OS cannot take: the window has no drag source.
const NO_OS_DRAG: DragError =
    DragError::Unsupported(Unsupported::new(UnsupportedReason::NotOnThisPlatform));

const COPY: TransferActions = TransferActions::COPY;
const MOVE: TransferActions = TransferActions::MOVE;

fn run_table(table: &str, cases: &[(&str, fn())]) {
    let failed: Vec<&str> = cases
        .iter()
        .filter(|(_, case)| catch_unwind(*case).is_err())
        .map(|(name, _)| *name)
        .collect();
    assert!(failed.is_empty(), "{table}: failing cases: {failed:?}");
}

type Log = Rc<RefCell<Vec<String>>>;

fn action_name(actions: TransferActions) -> String {
    actions
        .iter_names()
        .map(|(name, _)| name)
        .collect::<Vec<_>>()
        .join("|")
}

fn logged(log: &Log) -> Vec<String> {
    log.borrow().clone()
}

// --- The OS side: a data source and a window ---------------------------------------------------

/// What the OS side saw of the transport.
#[derive(Default)]
struct RecordingSource {
    feedback: RefCell<Vec<(DataTransferId, DropFeedback)>>,
    concluded: RefCell<Vec<DataTransferId>>,
    /// What became of each concluded drop.
    conclusions: RefCell<Vec<DropConclusion>>,
    /// Concluding a drop panics, as a failing backend would.
    fail_conclude: std::sync::atomic::AtomicBool,
    /// The next drop feedback panics after it is recorded, as a failing backend would.
    fail_feedback: std::sync::atomic::AtomicBool,
    requests: RefCell<Vec<(DataTransferId, RepresentationIndex, TransferCompleter)>>,
}

impl DragTransport for RecordingSource {
    fn request(
        &self,
        id: DataTransferId,
        representation: RepresentationIndex,
        _limits: TransferLimits,
    ) -> TransferRequest {
        let (request, completer) = TransferRequest::pending();
        self.requests
            .borrow_mut()
            .push((id, representation, completer));
        request
    }

    fn update_drop_feedback(&self, id: DataTransferId, feedback: DropFeedback) {
        self.feedback.borrow_mut().push((id, feedback));
        assert!(
            !self
                .fail_feedback
                .swap(false, std::sync::atomic::Ordering::SeqCst),
            "feedback failure"
        );
    }

    fn conclude_drop(&self, id: DataTransferId, conclusion: DropConclusion) {
        self.concluded.borrow_mut().push(id);
        self.conclusions.borrow_mut().push(conclusion);
        assert!(
            !self.fail_conclude.load(std::sync::atomic::Ordering::SeqCst),
            "conclude failure"
        );
    }
}

thread_local! {
    #[cfg_attr(target_os = "android", allow(clippy::missing_const_for_thread_local, reason = "Const initializer; Android std macro false positive: https://github.com/rust-lang/rust-clippy/issues/13422"))]
    static STARTED: RefCell<Vec<OsDragRequest>> = const { RefCell::new(Vec::new()) };
}

struct FakeDragSource(OsDragStart);

impl PlatformDragSource for FakeDragSource {
    fn start_timing(&self) -> OsDragStart {
        self.0
    }

    fn start(&self, request: OsDragRequest) -> Result<(), DragError> {
        STARTED.with(|started| started.borrow_mut().push(request));
        Ok(())
    }
}

/// A 100 × 100 window whose system starts OS drag sessions at `source`'s
/// timing, or none.
fn window(source: Option<OsDragStart>) -> Rc<dyn PlatformWindow> {
    let window = flui_platform::testing::MockWindow::new().with_size(100.0, 100.0);
    Rc::new(match source {
        Some(timing) => window.with_drag_source(Rc::new(FakeDragSource(timing))),
        None => window,
    })
}

fn desktop() -> Rc<dyn PlatformWindow> {
    window(Some(OsDragStart::OnLeavingWindow))
}

// --- Receivers and the hit test ------------------------------------------------------------------

struct Spot {
    name: &'static str,
    log: Log,
    answer: Cell<Option<TransferActions>>,
    on_enter: RefCell<Option<Box<dyn Fn()>>>,
    on_leave: RefCell<Option<Box<dyn Fn()>>>,
    spring: Option<SpringLoading>,
    scopes: RefCell<Vec<DragScope>>,
    values: RefCell<Vec<Option<String>>>,
    /// Ask for the text representation on entry, keeping the request.
    fetch_text: bool,
    fetched: RefCell<Vec<DragFetch>>,
    on_spring: RefCell<Option<Box<dyn Fn()>>>,
    on_autoscroll: RefCell<Option<AutoscrollHook>>,
    on_drop: RefCell<Option<Box<dyn Fn()>>>,
}

type AutoscrollHook = Box<dyn Fn(Duration) -> Autoscroll>;

impl Spot {
    fn note(&self, what: &str) {
        self.log.borrow_mut().push(format!("{}:{what}", self.name));
    }

    fn feedback(&self) -> DropFeedback {
        DropFeedback {
            accept: self.answer.get(),
        }
    }
}

impl DropReceiver for Spot {
    fn drag_entered(&self, drag: &DragView<'_>, _at: DragPoint) -> DropFeedback {
        self.note("enter");
        self.scopes.borrow_mut().push(drag.scope());
        self.values
            .borrow_mut()
            .push(drag.value::<String>().cloned());
        if self.fetch_text
            && let Some(fetch) = drag.request(&TransferFormat::Text, TransferLimits::default())
        {
            self.fetched.borrow_mut().push(fetch);
        }
        if let Some(hook) = &*self.on_enter.borrow() {
            hook();
        }
        self.feedback()
    }

    fn drag_moved(&self, _drag: &DragView<'_>, _at: DragPoint) -> DropFeedback {
        self.note("move");
        self.feedback()
    }

    fn drag_left(&self, _drag: &DragView<'_>) {
        self.note("left");
        if let Some(hook) = &*self.on_leave.borrow() {
            hook();
        }
    }

    fn dropped(&self, drag: &DragView<'_>, _at: DragPoint, action: TransferActions) {
        self.note(&format!("dropped {}", action_name(action)));
        self.values
            .borrow_mut()
            .push(drag.value::<String>().cloned());
        if let Some(hook) = &*self.on_drop.borrow() {
            hook();
        }
    }

    fn spring_loading(&self) -> Option<SpringLoading> {
        self.spring
    }

    fn spring_loaded(&self, _drag: &DragView<'_>) {
        self.note("spring");
        if let Some(hook) = &*self.on_spring.borrow() {
            hook();
        }
    }

    fn autoscroll(&self, _drag: &DragView<'_>, _at: DragPoint, elapsed: Duration) -> Autoscroll {
        let hook = self.on_autoscroll.borrow();
        let Some(hook) = hook.as_ref() else {
            return Autoscroll::Idle;
        };
        self.note(&format!("autoscroll {}ms", elapsed.as_millis()));
        hook(elapsed)
    }
}

/// Reports the receivers whose x range holds the position, in registration order.
struct Probe {
    spots: RefCell<Vec<(f64, f64, LocalPayloadTarget)>>,
    /// The x range past the window that a popup of it shows a page over.
    popup: Cell<Option<(f64, f64)>>,
    /// Whether a frame phase holds the tree, so no question about its popups is answered.
    busy: Cell<bool>,
}

impl HitTestProbe for Probe {
    fn probe(
        &self,
        position: Offset<f64>,
        _kind: PointerKind,
        result: &mut HitTestResult,
    ) -> Result<(), InteractionDispatchError> {
        for (low, high, target) in &*self.spots.borrow() {
            if (*low..*high).contains(&position.dx) {
                result.add(
                    HitTestEntry::new(RenderId::new(1)).metadata(HitMetadata::new(target.clone())),
                );
            }
        }
        Ok(())
    }

    fn shows_popup_at(&self, position: Offset<f64>) -> Result<bool, InteractionDispatchError> {
        if self.busy.get() {
            return Err(InteractionDispatchError::TreeBusy);
        }
        let popup = self.popup.get();
        Ok(popup.is_some_and(|(low, high)| (low..high).contains(&position.dx)))
    }
}

struct Observer(Log);

impl DragObserver for Observer {
    fn moved(&self, _at: DragPoint) {
        self.0.borrow_mut().push("observer:moved".to_owned());
    }
    fn escalation_refused(&self, error: DragError) {
        self.0
            .borrow_mut()
            .push(format!("observer:refused {error}"));
    }
    fn lifted(&self) {
        self.0.borrow_mut().push("observer:lifted".to_owned());
    }
    fn left(&self) {
        self.0.borrow_mut().push("observer:left".to_owned());
    }
    fn ended(&self, outcome: DragOutcome) {
        self.0
            .borrow_mut()
            .push(format!("observer:ended {outcome:?}"));
    }
}

struct Fixture {
    dispatch: InteractionDispatchHandle,
    owner: Rc<DragOwner>,
    handle: DragHandle,
    log: Log,
    source: Rc<RecordingSource>,
    probe: Rc<Probe>,
    hit: HitTestHandle,
    /// How many offers the simulated OS minted: the next one's slot.
    offers: Cell<u32>,
    presentation: PresentationId,
    windows: RefCell<Vec<Rc<dyn PlatformWindow>>>,
    /// The pointer kinds an OS drag's hit tests asked for, in order.
    hit_kinds: Rc<RefCell<Vec<PointerKind>>>,
    /// How many times the owner was woken for a drop it can now conclude.
    wakes: Arc<AtomicUsize>,
}

fn presentation(n: usize) -> PresentationId {
    PresentationId::new(n)
}

fn nonce() -> ProcessNonce {
    ProcessNonce::from_raw(NonZeroU64::new(0xa11ce).expect("nonzero"))
}

impl Fixture {
    fn new(lane: &InteractionLane) -> Self {
        Self::in_runtime(lane, 1, nonce())
    }

    fn in_runtime(lane: &InteractionLane, runtime: usize, nonce: ProcessNonce) -> Self {
        let dispatch = lane.dispatch_handle();
        let source = Rc::new(RecordingSource::default());
        let wakes = Arc::new(AtomicUsize::new(0));
        let wake = Arc::clone(&wakes);
        let owner = Rc::new(DragOwner::new(
            nonce,
            UiRuntimeId::new(runtime),
            source.clone(),
            Arc::new(move || {
                wake.fetch_add(1, Ordering::SeqCst);
            }),
        ));
        let probe = Rc::new(Probe {
            spots: RefCell::new(Vec::new()),
            popup: Cell::new(None),
            busy: Cell::new(false),
        });
        let hit = HitTestHandle::new(dispatch.clone(), probe.clone());
        let handle = owner.handle();
        owner.attach_presentation(
            presentation(1),
            WindowId::try_from_raw(1).expect("a nonzero window id"),
            hit.clone(),
        );
        Self {
            dispatch,
            owner,
            handle,
            log: Rc::default(),
            source,
            probe,
            hit,
            offers: Cell::new(0),
            presentation: presentation(1),
            windows: RefCell::default(),
            hit_kinds: Rc::default(),
            wakes,
        }
    }

    /// A receiver over x in `low..high` answering `answer` to every hover.
    fn spot(
        &self,
        name: &'static str,
        low: f64,
        high: f64,
        answer: Option<TransferActions>,
    ) -> Rc<Spot> {
        self.spring_spot(name, low, high, answer, None)
    }

    /// [`Self::spot`] with a spring-loading policy.
    fn spring_spot(
        &self,
        name: &'static str,
        low: f64,
        high: f64,
        answer: Option<TransferActions>,
        spring: Option<SpringLoading>,
    ) -> Rc<Spot> {
        let spot = self.unregistered(name, answer, spring);
        self.register(&spot, low, high);
        spot
    }

    /// A receiver no node carries yet.
    fn unregistered(
        &self,
        name: &'static str,
        answer: Option<TransferActions>,
        spring: Option<SpringLoading>,
    ) -> Rc<Spot> {
        Rc::new(Spot {
            name,
            log: Rc::clone(&self.log),
            answer: Cell::new(answer),
            on_enter: RefCell::new(None),
            on_leave: RefCell::new(None),
            spring,
            scopes: RefCell::default(),
            values: RefCell::default(),
            fetch_text: false,
            fetched: RefCell::default(),
            on_spring: RefCell::new(None),
            on_autoscroll: RefCell::new(None),
            on_drop: RefCell::new(None),
        })
    }

    fn register(&self, spot: &Rc<Spot>, low: f64, high: f64) -> LocalPayloadTarget {
        let target = self
            .dispatch
            .register_local_payload(Rc::new(DropReceiverSlot(spot.clone())))
            .expect("active lane");
        self.probe
            .spots
            .borrow_mut()
            .push((low, high, target.clone()));
        target
    }

    /// An OS offer of plain text, as another application would make it.
    fn text_offer(&self) -> DataTransferOffer {
        let representations: Arc<[_]> = Arc::from(vec![
            flui_platform::transfer::data::RepresentationDescriptor {
                format: TransferFormat::Text,
                declared_len: None,
            },
        ]);
        DataTransferOffer::new(self.mint(), representations)
    }

    fn start(&self, window: Rc<dyn PlatformWindow>, allowed: AllowedActions) -> DragSession {
        self.start_with(
            window,
            allowed,
            None,
            vec![DragItem::new().with_value("payload".to_owned())],
        )
    }

    fn start_with(
        &self,
        window: Rc<dyn PlatformWindow>,
        allowed: AllowedActions,
        reach: Option<DragReach>,
        items: Vec<DragItem>,
    ) -> DragSession {
        self.start_pressed(window, allowed, reach, items, None)
    }

    /// [`Self::start_with`], begun by the press sequence `press`.
    fn start_pressed(
        &self,
        window: Rc<dyn PlatformWindow>,
        allowed: AllowedActions,
        reach: Option<DragReach>,
        items: Vec<DragItem>,
        press: Option<PressId>,
    ) -> DragSession {
        let mut start = DragStart::new(self.presentation, items, allowed)
            .pointer(PointerSource::new(
                PointerId::try_from(1_u64).expect("pointer"),
                PointerKind::Touch,
            ))
            .window(Rc::downgrade(&window))
            .hit_test(self.hit.clone())
            .observer(Rc::new(Observer(Rc::clone(&self.log))));
        if let Some(reach) = reach {
            start = start.reach(reach);
        }
        if let Some(press) = press {
            start = start.press(press);
        }
        // The session holds its window weakly; the fixture keeps it open.
        self.windows.borrow_mut().push(window);
        self.handle.start(start).expect("a valid drag starts")
    }

    fn offer_for(&self, request: &OsDragParts) -> DataTransferOffer {
        DataTransferOffer::new(self.mint(), Arc::from(request.terms.representations()))
    }

    /// A fresh offer id, as the OS's one table mints it: never one minted
    /// before.
    fn mint(&self) -> DataTransferId {
        let slot = self.offers.get();
        self.offers
            .set(slot.checked_add(1).expect("the test mints few offers"));
        DataTransferId::new_gen(slot, flui_foundation::generation::Generation::FIRST)
    }

    fn deliver(&self, presentation: PresentationId, event: DragDropEvent) {
        let probe = Rc::clone(&self.probe);
        let kinds = Rc::clone(&self.hit_kinds);
        let mut hit = move |position: Offset<f64>, kind: PointerKind| {
            kinds.borrow_mut().push(kind);
            let mut result = HitTestResult::new();
            probe
                .probe(position, kind, &mut result)
                .ok()
                .map(|()| result.path().to_vec())
        };
        self.owner.deliver(presentation, event, &mut hit);
    }

    /// Release the hovers held for `presentation`, one at a time, hit-testing as
    /// [`Self::deliver`] does.
    fn release(&self, presentation: PresentationId) {
        let probe = Rc::clone(&self.probe);
        let mut hit = move |position: Offset<f64>, kind: PointerKind| {
            let mut result = HitTestResult::new();
            probe
                .probe(position, kind, &mut result)
                .ok()
                .map(|()| result.path().to_vec())
        };
        for _ in 0..self.owner.held_count(presentation) {
            self.owner.release_next_held(presentation, &mut hit);
        }
    }
}

fn in_lane(body: impl FnOnce(&Fixture)) {
    let lane = InteractionLane::try_new().expect("owner lane");
    let fixture = Fixture::new(&lane);
    lane.enter(|| body(&fixture));
}

fn at(x: f64) -> Offset<f64> {
    Offset::new(x, 10.0)
}

fn moved(session: &DragSession, x: f64) -> MoveOutcome {
    session.pointer_moved(at(x), None).expect("a live session")
}

fn take_started() -> Vec<OsDragParts> {
    STARTED
        .with(|started| std::mem::take(&mut *started.borrow_mut()))
        .into_iter()
        .map(OsDragRequest::into_parts)
        .collect()
}

/// Enter `pending` on a backend that accepts it: the request the OS now holds.
fn enter_os(pending: PendingOsDrag) -> OsDragParts {
    pending
        .start(Some(&FakeDragSource(OsDragStart::OnLeavingWindow)))
        .expect("the backend accepts");
    take_started().pop().expect("started")
}

/// The single OS session `f`'s drags decided on, entered on a backend that
/// accepts it.
fn enter_one(f: &Fixture) -> OsDragParts {
    let mut pending = f.owner.take_pending_os_drags();
    assert_eq!(pending.len(), 1, "one OS session");
    enter_os(pending.remove(0))
}

// --- drop_reaches_only_last_accepting_target -----------------------------------------------------

fn drop_reaches_only_last_accepting_target() {
    in_lane(|f| {
        let a = f.spot("A", 0.0, 50.0, Some(COPY));
        let _b = f.spot("B", 50.0, 100.0, Some(COPY));
        let w = desktop();
        let session = f.start(Rc::clone(&w), AllowedActions::within(COPY));
        assert_eq!(moved(&session, 10.0), MoveOutcome::Tracking(Some(COPY)));
        assert_eq!(moved(&session, 80.0), MoveOutcome::Tracking(Some(COPY)));
        let outcome = session.pointer_released(at(80.0), None).expect("live");
        assert_eq!(outcome, Some(DragOutcome::Dropped { action: COPY }));
        assert_eq!(
            logged(&f.log),
            [
                "A:enter",
                "observer:moved",
                "A:left",
                "B:enter",
                "observer:moved",
                "B:move",
                "observer:moved",
                "B:dropped COPY",
                "observer:ended Dropped { action: TransferActions(COPY) }",
            ],
            "A left when the pointer moved on and never saw the drop"
        );
        drop(a);
    });
}

fn a_receiver_that_accepted_and_then_declined_gets_no_drop() {
    in_lane(|f| {
        let w = desktop();
        let c = f.spot("C", 0.0, 50.0, Some(COPY));
        let session = f.start(Rc::clone(&w), AllowedActions::within(COPY));
        moved(&session, 10.0);
        c.answer.set(None);
        assert_eq!(moved(&session, 20.0), MoveOutcome::Tracking(None));
        assert_eq!(
            session.pointer_released(at(20.0), None).expect("live"),
            Some(DragOutcome::Cancelled)
        );
        let log = logged(&f.log);
        assert!(
            !log.iter().any(|entry| entry.starts_with("C:dropped")),
            "{log:?}"
        );
    });
}

// --- declined_target_under_pointer_receives_leave -------------------------------------------------

fn declined_target_under_pointer_receives_leave() {
    in_lane(|f| {
        let declining = f.spot("D", 0.0, 100.0, None);
        let accepting = f.spot("E", 0.0, 100.0, Some(MOVE));
        let w = desktop();
        let session = f.start(Rc::clone(&w), AllowedActions::within(MOVE));
        moved(&session, 10.0);
        session.pointer_released(at(10.0), None).expect("live");
        let log = logged(&f.log);
        let count = |entry: &str| log.iter().filter(|line| *line == entry).count();
        assert_eq!(
            count("D:left"),
            1,
            "the declined receiver left once: {log:?}"
        );
        assert_eq!(count("E:left"), 0);
        assert_eq!(count("E:dropped MOVE"), 1);
        drop((declining, accepting));

        // Nothing accepts: every entered receiver leaves exactly once, none is dropped on.
        f.log.borrow_mut().clear();
        let g = f.spot("G", 0.0, 100.0, None);
        let session = f.start(Rc::clone(&w), AllowedActions::within(MOVE));
        moved(&session, 10.0);
        moved(&session, 11.0);
        session.cancel().expect("live");
        let log = logged(&f.log);
        assert_eq!(
            log.iter().filter(|line| *line == "G:left").count(),
            1,
            "{log:?}"
        );
        assert!(!log.iter().any(|line| line.contains("G:dropped")));
        drop(g);
    });
}

// --- concurrent_sessions_are_independent -----------------------------------------------------------

fn concurrent_sessions_are_independent() {
    in_lane(|f| {
        let _a = f.spot("A", 0.0, 50.0, Some(COPY));
        let _b = f.spot("B", 50.0, 100.0, Some(COPY));
        let w = desktop();
        let first = f.start(Rc::clone(&w), AllowedActions::within(COPY));
        let second = f.start(Rc::clone(&w), AllowedActions::within(COPY));
        assert_ne!(first.id(), second.id());
        moved(&first, 10.0);
        moved(&second, 80.0);
        first.cancel().expect("live");
        assert_eq!(
            second.stage(),
            Ok(DragStage::InWindow),
            "cancelling one leaves the other"
        );
        assert_eq!(first.stage(), Ok(DragStage::Concluded));
        assert_eq!(
            second.pointer_released(at(80.0), None).expect("live"),
            Some(DragOutcome::Dropped { action: COPY })
        );
        let log = logged(&f.log);
        assert!(log.contains(&"A:left".to_owned()), "{log:?}");
        assert!(log.contains(&"B:dropped COPY".to_owned()), "{log:?}");
        assert!(!log.contains(&"A:dropped COPY".to_owned()));
        assert_eq!(first.outcome(), Some(DragOutcome::Cancelled));
    });
}

// --- session_id_exhaustion_refuses_permanently ----------------------------------------------------

fn session_id_exhaustion_refuses_permanently() {
    let lane = InteractionLane::try_new().expect("lane");
    let f = Fixture::new(&lane);
    let owner = DragOwner::new(
        nonce(),
        UiRuntimeId::new(1),
        f.source.clone(),
        Arc::new(|| {}),
    )
    .with_session_mint(IdMint::<DragSessionId>::starting_after(u64::MAX - 1));
    let handle = owner.handle();
    let begin = || {
        handle.start(DragStart::new(
            f.presentation,
            vec![DragItem::new().with_value(1_u8)],
            AllowedActions::within(COPY),
        ))
    };
    let last = begin().expect("one id remains");
    assert_eq!(last.id().get(), u64::MAX);
    last.cancel().expect("live");
    drop(last);
    for _ in 0..3 {
        assert!(
            matches!(begin(), Err(DragError::IdExhausted)),
            "the mint wrapped or reissued"
        );
    }
}

// --- refusals --------------------------------------------------------------------------------------

fn refusals_at_start() {
    in_lane(|f| {
        let start = |items: Vec<DragItem>, allowed, reach: Option<DragReach>| {
            let mut start = DragStart::new(f.presentation, items, allowed);
            if let Some(reach) = reach {
                start = start.reach(reach);
            }
            f.handle.start(start).err()
        };
        let valued = || vec![DragItem::new().with_value(1_u8)];
        assert_eq!(
            start(valued(), AllowedActions::default(), None),
            Some(DragError::NoAllowedActions),
            "a_drag_with_no_allowed_actions_is_refused_at_start"
        );
        assert_eq!(
            start(valued(), AllowedActions::new(MOVE, COPY), None),
            Some(DragError::NoSerializedRepresentation),
            "outside_actions_without_a_serialized_representation_are_refused"
        );
        assert_eq!(
            start(
                valued(),
                AllowedActions::within(MOVE),
                Some(DragReach::System)
            ),
            Some(DragError::NoOutsideActions)
        );
        assert_eq!(
            start(
                vec![DragItem::new().with_text("hi")],
                AllowedActions::new(MOVE, COPY),
                None
            ),
            None,
            "outside actions with a serialized representation start"
        );
        let session = f
            .handle
            .start(DragStart::new(
                f.presentation,
                valued(),
                AllowedActions::within(MOVE),
            ))
            .expect("starts");
        session.cancel().expect("live");
        assert_eq!(session.cancel(), Err(DragError::SessionClosed));
        assert_eq!(
            session.pointer_moved(at(1.0), None),
            Err(DragError::SessionClosed)
        );
    });
}

// --- escalation ------------------------------------------------------------------------------------

/// A drag over a popup of its window past the edge is still in it, where the page holds no receiver
/// as well: it reaches the page's receivers, and leaves the window beside the popup.
///
/// Red-check: have `locate` ask for no popup, and the first move escalates.
/// ```diff
/// src/drag/owner.rs
/// -            Ok(true) => return here,
/// +            Ok(true) => {}
/// ```
#[test]
fn a_drag_over_a_popup_past_the_edge_has_not_left_its_window() {
    in_lane(|f| {
        let _item = f.spot("item", 160.0, 180.0, Some(COPY));
        f.probe.popup.set(Some((90.0, 200.0)));
        let reach = AllowedActions::new(MOVE | COPY, COPY);
        let items = vec![DragItem::new().with_text("hi")];
        let session = f.start_with(desktop(), reach, None, items);
        assert_eq!(moved(&session, 50.0), MoveOutcome::Tracking(None));
        assert_eq!(moved(&session, 150.0), MoveOutcome::Tracking(None), "a gap");
        assert_eq!(moved(&session, 170.0), MoveOutcome::Tracking(Some(COPY)));
        assert_eq!(moved(&session, 250.0), MoveOutcome::Escalating, "beside it");
    });
}

/// Past the window's edge a busy tree does not say whether a popup is there: the drag stays in its
/// window with the targets it had until a move is answered, and a release drops nowhere.
///
/// Fails when no answer is taken for no popup, which hands the drag to the OS for good.
#[test]
fn a_busy_tree_past_the_edge_hands_nothing_to_the_os() {
    in_lane(|f| {
        let _item = f.spot("item", 0.0, 90.0, Some(COPY));
        let start = || {
            let items = vec![DragItem::new().with_text("hi")];
            f.start_with(
                desktop(),
                AllowedActions::new(MOVE | COPY, COPY),
                None,
                items,
            )
        };
        let session = start();
        let over_item = MoveOutcome::Tracking(Some(COPY));
        assert_eq!(moved(&session, 50.0), over_item);
        f.probe.busy.set(true);
        assert_eq!(moved(&session, 150.0), over_item, "the targets stay");
        assert_eq!(
            session.pointer_released(at(150.0), None).expect("live"),
            Some(DragOutcome::Cancelled),
            "the item is not where the pointer is"
        );
        f.probe.busy.set(false);
        let session = start();
        assert_eq!(moved(&session, 150.0), MoveOutcome::Escalating);
    });
}

fn escalates_only_outside_window_with_outside_actions_or_sibling_presentation() {
    struct Case {
        name: &'static str,
        window: fn() -> Rc<dyn PlatformWindow>,
        allowed: AllowedActions,
        reach: Option<DragReach>,
        sibling: bool,
        outside: bool,
        expect: Expect,
    }
    enum Expect {
        InWindow,
        Full,
        IdentityOnly,
        Refused,
    }
    let text = || vec![DragItem::new().with_text("hi").with_value(1_u8)];
    let cases = [
        Case {
            name: "inside the window nothing escalates",
            window: desktop,
            allowed: AllowedActions::new(MOVE, COPY),
            reach: None,
            sibling: true,
            outside: false,
            expect: Expect::InWindow,
        },
        Case {
            name: "outside with outside actions offers everything",
            window: desktop,
            allowed: AllowedActions::new(MOVE, COPY),
            reach: None,
            sibling: false,
            outside: true,
            expect: Expect::Full,
        },
        Case {
            name: "outside with no outside actions and no sibling is a move with no target",
            window: desktop,
            allowed: AllowedActions::within(MOVE),
            reach: None,
            sibling: false,
            outside: true,
            expect: Expect::InWindow,
        },
        Case {
            name: "a sibling presentation makes an identity-only session",
            window: desktop,
            allowed: AllowedActions::within(MOVE),
            reach: None,
            sibling: true,
            outside: true,
            expect: Expect::IdentityOnly,
        },
        Case {
            name: "window reach never leaves the window",
            window: desktop,
            allowed: AllowedActions::within(MOVE),
            reach: Some(DragReach::Window),
            sibling: true,
            outside: true,
            expect: Expect::InWindow,
        },
        Case {
            name: "a backend without a drag source refuses",
            window: || window(None),
            allowed: AllowedActions::new(MOVE, COPY),
            reach: None,
            sibling: false,
            outside: true,
            expect: Expect::Refused,
        },
    ];
    for case in cases {
        let lane = InteractionLane::try_new().expect("lane");
        let f = Fixture::new(&lane);
        lane.enter(|| {
            if case.sibling {
                f.owner.attach_presentation(
                    presentation(2),
                    WindowId::try_from_raw(2).expect("a nonzero window id"),
                    f.hit.clone(),
                );
            }
            let w = (case.window)();
            let session = f.start_with(Rc::clone(&w), case.allowed, case.reach, text());
            let x = if case.outside { 150.0 } else { 50.0 };
            let outcome = moved(&session, x);
            let mut pending = f.owner.take_pending_os_drags();
            let name = case.name;
            match case.expect {
                Expect::InWindow => {
                    assert!(pending.is_empty(), "{name}");
                    assert_eq!(outcome, MoveOutcome::Tracking(None), "{name}");
                    assert_eq!(session.stage(), Ok(DragStage::InWindow), "{name}");
                }
                Expect::Refused => {
                    assert!(pending.is_empty(), "{name}");
                    assert_eq!(outcome, MoveOutcome::Refused(NO_OS_DRAG), "{name}");
                    assert_eq!(session.stage(), Ok(DragStage::InWindow), "{name}");
                    assert_eq!(
                        logged(&f.log)
                            .iter()
                            .filter(|l| l.starts_with("observer:refused"))
                            .count(),
                        1,
                        "{name}"
                    );
                    moved(&session, 160.0);
                    assert_eq!(
                        logged(&f.log)
                            .iter()
                            .filter(|l| l.starts_with("observer:refused"))
                            .count(),
                        1,
                        "{name}: told once"
                    );
                }
                Expect::Full => {
                    assert_eq!(outcome, MoveOutcome::Escalating, "{name}");
                    assert_eq!(pending.len(), 1, "{name}");
                    let request = enter_os(pending.remove(0));
                    assert_eq!(request.terms.allowed(), COPY | MOVE, "{name}");
                    assert_eq!(
                        request.terms.representations().len(),
                        2,
                        "text and identity: {name}"
                    );
                    assert_eq!(session.stage(), Ok(DragStage::System), "{name}");
                    // A refusal names the session by its full identity: the same session
                    // number in another runtime is not this drag.
                    let key = session.key().expect("live");
                    let foreign = flui_platform::transfer::drag::DragSessionKey::new(
                        key.nonce(),
                        UiRuntimeId::new(9),
                        key.session(),
                    );
                    f.owner.os_drag_refused(foreign, NO_OS_DRAG);
                    assert_eq!(
                        session.stage(),
                        Ok(DragStage::System),
                        "{name}: foreign refusal"
                    );
                    f.owner.os_drag_refused(key, NO_OS_DRAG);
                    assert_eq!(session.stage(), Ok(DragStage::InWindow), "{name}: refused");
                }
                Expect::IdentityOnly => {
                    assert_eq!(outcome, MoveOutcome::Escalating, "{name}");
                    assert_eq!(pending.len(), 1, "{name}");
                    let request = enter_os(pending.remove(0));
                    assert_eq!(
                        request.terms.allowed(),
                        MOVE,
                        "within_app is advertised: {name}"
                    );
                    assert_eq!(
                        request.terms.representations().len(),
                        1,
                        "identity only: {name}"
                    );
                    assert_eq!(session.stage(), Ok(DragStage::System), "{name}");
                }
            }
        });
    }
}

/// The host could not start the OS session a drag escalated to: back in its
/// window the drag targets and drops as before, and it does not ask the
/// backend that refused again.
fn a_refused_os_drag_still_drops_in_its_window() {
    in_lane(|f| {
        let _target = f.spot("T", 0.0, 50.0, Some(COPY));
        let w = desktop();
        let session = f.start_with(
            Rc::clone(&w),
            AllowedActions::new(COPY, COPY),
            None,
            vec![
                DragItem::new()
                    .with_value("payload".to_owned())
                    .with_text("payload"),
            ],
        );
        assert_eq!(moved(&session, 150.0), MoveOutcome::Escalating);
        let mut pending = f.owner.take_pending_os_drags();
        assert_eq!(pending.len(), 1);
        let pending = pending.remove(0);
        let key = pending.key();
        assert_eq!(
            pending.start(None),
            Err(NO_OS_DRAG),
            "a window with no drag source refuses"
        );
        assert_eq!(
            session.stage(),
            Ok(DragStage::System),
            "until the host says so"
        );
        f.owner.os_drag_refused(key, NO_OS_DRAG);
        assert_eq!(
            moved(&session, 10.0),
            MoveOutcome::Tracking(Some(COPY)),
            "the receiver under the pointer is entered again"
        );
        assert_eq!(moved(&session, 150.0), MoveOutcome::Refused(NO_OS_DRAG));
        assert!(
            !f.owner.has_pending_os_drags(),
            "the refused start is not asked for again"
        );
        moved(&session, 10.0);
        assert_eq!(
            session.pointer_released(at(10.0), None).expect("live"),
            Some(DragOutcome::Dropped { action: COPY })
        );
        assert!(logged(&f.log).contains(&"T:dropped COPY".to_owned()));
    });
}

fn an_at_start_backend_decides_at_the_start_and_never_escalates_later() {
    let lane = InteractionLane::try_new().expect("lane");
    let f = Fixture::new(&lane);
    lane.enter(|| {
        f.owner.attach_presentation(
            presentation(2),
            WindowId::try_from_raw(2).expect("a nonzero window id"),
            f.hit.clone(),
        );
        let web = window(Some(OsDragStart::AtStart));
        let items = || vec![DragItem::new().with_value(1_u8)];
        let session = f.start_with(Rc::clone(&web), AllowedActions::within(MOVE), None, items());
        assert_eq!(
            session.stage(),
            Ok(DragStage::EscalationPending),
            "decided at the start"
        );
        assert_eq!(f.owner.take_pending_os_drags().len(), 1);

        // Window reach is not an OS session even at the start.
        let reorder = f.start_with(
            Rc::clone(&web),
            AllowedActions::within(MOVE),
            Some(DragReach::Window),
            items(),
        );
        assert_eq!(reorder.stage(), Ok(DragStage::Armed));
        assert_eq!(
            moved(&reorder, 150.0),
            MoveOutcome::Tracking(None),
            "never mid-drag"
        );
        assert!(f.owner.take_pending_os_drags().is_empty());

        // No sibling: nothing at the start, nothing later.
        let lone = Fixture::new(&InteractionLane::try_new().expect("lane"));
        let session = lone.start_with(Rc::clone(&web), AllowedActions::within(MOVE), None, items());
        assert_eq!(session.stage(), Ok(DragStage::Armed));
        // An unavailable backend refuses a start that needs the OS.
        let none = window(None);
        let refused = f.handle.start(
            DragStart::new(
                f.presentation,
                vec![DragItem::new().with_text("x")],
                AllowedActions::new(MOVE, COPY),
            )
            .window(Rc::downgrade(&none)),
        );
        assert!(
            refused.is_ok(),
            "an at-leave backend without a source starts in-window"
        );
        drop(none);
    });
}

// --- the OS delivers the drag to a sibling presentation of the same runtime -----------------------

fn drag_between_presentations_of_one_runtime_redeems_the_value() {
    let lane = InteractionLane::try_new().expect("lane");
    let f = Fixture::new(&lane);
    lane.enter(|| {
        let sibling = presentation(2);
        f.owner.attach_presentation(
            sibling,
            WindowId::try_from_raw(2).expect("a nonzero window id"),
            f.hit.clone(),
        );
        let target = f.spot("S", 0.0, 100.0, Some(MOVE));
        let w = desktop();
        let session = f.start(Rc::clone(&w), AllowedActions::within(MOVE));
        assert_eq!(moved(&session, 150.0), MoveOutcome::Escalating);
        let request = enter_one(&f);
        assert_eq!(
            request.terms.allowed(),
            MOVE,
            "the identity-only session advertises within_app"
        );
        let offer = f.offer_for(&request);
        let id = offer.id();

        f.deliver(
            sibling,
            DragDropEvent::Entered {
                offer,
                allowed: MOVE,
                position: Some(Point::new(5.0, 5.0)),
            },
        );
        assert_eq!(
            *target.values.borrow(),
            [Some("payload".to_owned())],
            "the sibling redeems the value"
        );
        assert_eq!(*target.scopes.borrow(), [DragScope::Runtime]);
        assert_eq!(
            *f.hit_kinds.borrow(),
            [PointerKind::Touch],
            "the hit test asks with the touch the session started from, so a touch gets \
             touch-sized targets"
        );
        assert_eq!(
            *f.source.feedback.borrow_mut(),
            [(id, DropFeedback { accept: Some(MOVE) })],
            "the answer reaches the OS as drop feedback"
        );

        f.deliver(
            sibling,
            DragDropEvent::Dropped {
                id,
                action: MOVE,
                position: Some(Point::new(5.0, 5.0)),
            },
        );
        assert_eq!(
            target.values.borrow().last(),
            Some(&Some("payload".to_owned()))
        );
        assert!(logged(&f.log).contains(&"S:dropped MOVE".to_owned()));
        assert_eq!(
            *f.source.concluded.borrow_mut(),
            [id],
            "the OS is told the target is done"
        );

        (request.on_end)(OsDragEnd::Dropped(MOVE));
        assert_eq!(
            session.outcome(),
            Some(DragOutcome::Dropped { action: MOVE })
        );
        assert!(
            logged(&f.log)
                .contains(&"observer:ended Dropped { action: TransferActions(MOVE) }".to_owned())
        );
    });
}

// --- a drop stays open at the OS while a request made from it is outstanding --------------------

fn a_drop_is_concluded_once_its_requests_resolve() {
    in_lane(|f| {
        let target = Rc::new(Spot {
            name: "T",
            log: Rc::clone(&f.log),
            answer: Cell::new(Some(COPY)),
            on_enter: RefCell::new(None),
            on_leave: RefCell::new(None),
            spring: None,
            scopes: RefCell::default(),
            values: RefCell::default(),
            fetch_text: true,
            fetched: RefCell::default(),
            on_spring: RefCell::new(None),
            on_autoscroll: RefCell::new(None),
            on_drop: RefCell::new(None),
        });
        f.register(&target, 0.0, 100.0);
        let offer = f.text_offer();
        let id = offer.id();
        let here = Some(Point::new(5.0, 5.0));
        f.deliver(
            f.presentation,
            DragDropEvent::Entered {
                offer,
                allowed: COPY,
                position: here,
            },
        );
        f.deliver(
            f.presentation,
            DragDropEvent::Dropped {
                id,
                action: COPY,
                position: here,
            },
        );
        assert!(logged(&f.log).contains(&"T:dropped COPY".to_owned()));
        assert_eq!(
            *f.hit_kinds.borrow(),
            [PointerKind::Unknown],
            "another application's drag names no pointer and a resting drop does not re-hit-test"
        );
        assert!(
            f.source.concluded.borrow_mut().is_empty(),
            "the fetch made on entry is outstanding"
        );
        assert_eq!(
            f.owner.next_deadline(),
            None,
            "nothing to do until it resolves"
        );
        f.owner.tick(EventTime::from_nanos(1));
        assert!(f.source.concluded.borrow_mut().is_empty());

        drop(
            target
                .fetched
                .borrow_mut()
                .pop()
                .expect("a request was made"),
        );
        assert_eq!(
            f.owner.next_deadline(),
            Some(EventTime::from_nanos(0)),
            "the resolved drop asks for a turn at once"
        );
        f.owner.tick(EventTime::from_nanos(2));
        assert_eq!(
            *f.source.concluded.borrow_mut(),
            [id],
            "the OS hears the target is done"
        );
        assert_eq!(f.owner.next_deadline(), None);
    });
}

/// How one request of a [`Taker`] ends.
#[derive(Clone, Copy, Debug)]
enum Ends {
    Served,
    Refused,
    /// The payload is past the limit the target asked under.
    TooLarge,
    /// The target lets go of the request.
    Dropped,
}

/// Accepts a copy, asking for the text a number of times on entry and as it takes
/// the drop.
struct Taker {
    on_entry: usize,
    at_drop: usize,
    panics: bool,
    lacks_format: bool,
    /// What the target fails with as the drag leaves it, once.
    leaves: Cell<Option<&'static str>>,
    fetches: RefCell<Vec<DragFetch>>,
}

impl Taker {
    fn ask(&self, drag: &DragView<'_>, times: usize) {
        let limits = TransferLimits::default().with_max_bytes(5);
        for _ in 0..times {
            let fetch = drag.request(&TransferFormat::Text, limits);
            self.fetches
                .borrow_mut()
                .push(fetch.expect("the drag offers text"));
        }
    }

    /// End the oldest requests as `ends` says, in the order they were made.
    fn end(&self, source: &RecordingSource, ends: &[Ends]) {
        for end in ends {
            let fetch = self.fetches.borrow_mut().remove(0);
            let (_, _, completer) = source.requests.borrow_mut().remove(0);
            completer.complete(match end {
                Ends::Refused => Err(TransferError::SourceGone),
                Ends::TooLarge => Ok(TransferPayload::Text("too long".into())),
                Ends::Served | Ends::Dropped => Ok(TransferPayload::Text("hello".into())),
            });
            if !matches!(end, Ends::Dropped) {
                let mut context = std::task::Context::from_waker(std::task::Waker::noop());
                let polled = std::pin::pin!(fetch).as_mut().poll(&mut context);
                assert!(polled.is_ready());
            }
        }
    }
}

impl DropReceiver for Taker {
    fn drag_entered(&self, drag: &DragView<'_>, _: DragPoint) -> DropFeedback {
        self.ask(drag, self.on_entry);
        DropFeedback { accept: Some(COPY) }
    }
    fn drag_moved(&self, _: &DragView<'_>, _: DragPoint) -> DropFeedback {
        DropFeedback { accept: Some(COPY) }
    }
    fn drag_left(&self, _: &DragView<'_>) {
        if let Some(failure) = self.leaves.take() {
            panic!("{failure}");
        }
    }
    fn dropped(&self, drag: &DragView<'_>, _: DragPoint, _: TransferActions) {
        if self.lacks_format {
            let absent = drag.request(&TransferFormat::Html, TransferLimits::default());
            assert!(absent.is_none(), "the drag offers text alone");
        }
        self.ask(drag, self.at_drop);
        assert!(!self.panics, "the target fails taking the drop");
    }
}

/// The source hears that a drop was taken only where its target has the data: a source of a move
/// deletes its original on that word. Whatever the target asked for as it took the drop counts, and
/// so do the requests of its hover still outstanding then; one that asked and was given nothing has
/// nothing. A drop whose target failed, or that no target took, did nothing.
fn a_drop_is_taken_with_all_its_target_asked_for() {
    use DropConclusion::{Failed, Taken};
    use Ends::{Dropped, Refused, Served, TooLarge};

    struct Row {
        what: &'static str,
        /// The requests made on entry that end before the drop, then the others.
        on_entry: [&'static [Ends]; 2],
        at_drop: &'static [Ends],
        /// The action the OS resolved; the target accepts a copy.
        action: TransferActions,
        panics: bool,
        /// The target asks for a format the drag does not carry before the others.
        lacks_format: bool,
        conclusion: DropConclusion,
    }
    let row = |what, on_entry, at_drop, conclusion| Row {
        what,
        on_entry,
        at_drop,
        action: COPY,
        panics: false,
        lacks_format: false,
        conclusion,
    };
    let rows = [
        row("asks for nothing", [&[], &[]], &[], Taken),
        row("served", [&[], &[]], &[Served, Served], Taken),
        row("one refused", [&[], &[]], &[Refused, Served], Failed),
        row("over its limit", [&[], &[]], &[TooLarge], Failed),
        row("lets go of it", [&[], &[]], &[Dropped], Failed),
        row("served from the hover", [&[], &[Served]], &[], Taken),
        row("refused from the hover", [&[], &[Refused]], &[], Failed),
        row(
            "was refused while it hovered",
            [&[Refused], &[]],
            &[],
            Failed,
        ),
        row("let go while it hovered", [&[Dropped], &[]], &[], Failed),
        row(
            "lets go of the second of two asked for on the hover",
            [&[Served], &[Dropped]],
            &[],
            Failed,
        ),
        row(
            "let go of the second while it hovered",
            [&[Served, Dropped], &[]],
            &[],
            Taken,
        ),
        row("lets go of the hover's", [&[], &[Dropped]], &[], Failed),
        row(
            "counts on the hover's too",
            [&[], &[Refused]],
            &[Served],
            Failed,
        ),
        row("asks again", [&[Refused], &[Dropped]], &[Served], Taken),
        Row {
            lacks_format: true,
            ..row("asks for what the drag lacks", [&[], &[]], &[], Failed)
        },
        Row {
            lacks_format: true,
            ..row("finds another format", [&[], &[]], &[Served], Taken)
        },
        Row {
            panics: true,
            ..row("fails", [&[], &[]], &[Served], Failed)
        },
        Row {
            action: MOVE,
            ..row("nobody accepts the action", [&[], &[]], &[], Failed)
        },
    ];
    for row in rows {
        in_lane(|f| {
            let [before, outstanding] = row.on_entry;
            let target = Rc::new(Taker {
                on_entry: before.len() + outstanding.len(),
                at_drop: row.at_drop.len(),
                panics: row.panics,
                lacks_format: row.lacks_format,
                leaves: Cell::new(None),
                fetches: RefCell::default(),
            });
            let slot = Rc::new(DropReceiverSlot(target.clone()));
            let registered = f.dispatch.register_local_payload(slot);
            let registered = registered.expect("active lane");
            f.probe.spots.borrow_mut().push((0.0, 100.0, registered));
            let offer = f.text_offer();
            let id = offer.id();
            let position = Some(Point::new(5.0, 5.0));
            f.deliver(
                f.presentation,
                DragDropEvent::Entered {
                    offer,
                    allowed: COPY | MOVE,
                    position,
                },
            );
            target.end(&f.source, before);
            let action = row.action;
            let told = catch_unwind(AssertUnwindSafe(|| {
                f.deliver(
                    f.presentation,
                    DragDropEvent::Dropped {
                        id,
                        action,
                        position,
                    },
                );
            }));
            assert_eq!(told.is_err(), row.panics, "{}", row.what);
            target.end(&f.source, outstanding);
            target.end(&f.source, row.at_drop);
            f.owner.tick(EventTime::from_nanos(1));
            assert_eq!(
                *f.source.concluded.borrow(),
                [id],
                "{}: concluded once",
                row.what
            );
            assert_eq!(
                *f.source.conclusions.borrow(),
                [row.conclusion],
                "{}",
                row.what
            );
        });
    }
}

/// Accepts a move, looks at it as `enter` says while it hovers, and takes it as `take` says.
struct Takes {
    enter: fn(&DragView<'_>) -> Option<DragFetch>,
    take: fn(&DragView<'_>),
    /// What `enter` asked for and kept.
    held: RefCell<Option<DragFetch>>,
}

impl DropReceiver for Takes {
    fn drag_entered(&self, drag: &DragView<'_>, _: DragPoint) -> DropFeedback {
        *self.held.borrow_mut() = (self.enter)(drag);
        DropFeedback { accept: Some(MOVE) }
    }
    fn drag_moved(&self, _: &DragView<'_>, _: DragPoint) -> DropFeedback {
        DropFeedback { accept: Some(MOVE) }
    }
    fn drag_left(&self, _: &DragView<'_>) {}
    fn dropped(&self, drag: &DragView<'_>, _: DragPoint, _: TransferActions) {
        (self.take)(drag);
    }
}

/// Ask for `format` in no more than `max_bytes`, and let the answer go unread.
fn ask(drag: &DragView<'_>, format: &TransferFormat, max_bytes: u64) {
    drop(drag.request(format, TransferLimits::default().with_max_bytes(max_bytes)));
}

/// A move inside its own application takes the item away only where the target has it, whichever
/// way it was dropped: released over the target, pasted into it, or through an OS session. The
/// data is there as the target asks, so the source hears at once.
fn a_drag_of_the_runtime_ends_as_its_target_took_the_data() {
    use DropConclusion::{Failed, Taken};

    type Row = (&'static str, fn(&DragView<'_>), DropConclusion);
    type HoverRow = (
        &'static str,
        fn(&DragView<'_>) -> Option<DragFetch>,
        DropConclusion,
    );
    // What the target saw of the drag while it hovered, before a drop that brought it nothing.
    let hovers: [HoverRow; 5] = [
        (
            "looked at the value",
            |drag| {
                assert!(drag.value::<String>().is_some());
                assert_eq!(drag.values::<String>().count(), 1);
                None
            },
            Failed,
        ),
        (
            "asked for the text and let it go",
            |drag| {
                ask(drag, &TransferFormat::Text, 5);
                None
            },
            Failed,
        ),
        (
            "holds the text",
            |drag| drag.request(&TransferFormat::Text, TransferLimits::default()),
            Taken,
        ),
        (
            "holds the text past its limit",
            |drag| {
                let limits = TransferLimits::default().with_max_bytes(4);
                drag.request(&TransferFormat::Text, limits)
            },
            Failed,
        ),
        (
            "read the text",
            |drag| {
                let limits = TransferLimits::default();
                let fetch = drag.request(&TransferFormat::Text, limits)?;
                let mut context = std::task::Context::from_waker(std::task::Waker::noop());
                assert!(std::pin::pin!(fetch).as_mut().poll(&mut context).is_ready());
                None
            },
            Taken,
        ),
    ];
    let takes: [Row; 10] = [
        ("asks for nothing", |_| {}, Taken),
        (
            "takes the value",
            |drag| assert!(drag.value::<String>().is_some()),
            Taken,
        ),
        (
            "is given the text",
            |drag| ask(drag, &TransferFormat::Text, 5),
            Taken,
        ),
        (
            "asks for less than the text",
            |drag| ask(drag, &TransferFormat::Text, 4),
            Failed,
        ),
        (
            "asks for what the drag lacks",
            |drag| ask(drag, &TransferFormat::Html, 5),
            Failed,
        ),
        (
            "looks for a value the drag lacks",
            |drag| assert!(drag.value::<u8>().is_none()),
            Failed,
        ),
        (
            "looks for values the drag lacks",
            |drag| assert_eq!(drag.values::<u8>().count(), 0),
            Failed,
        ),
        (
            "finds another value than it looked for",
            |drag| {
                assert!(drag.value::<u8>().is_none());
                assert!(drag.value::<String>().is_some());
            },
            Taken,
        ),
        (
            "takes one value of several",
            |drag| assert_eq!(drag.values::<String>().count(), 1),
            Taken,
        ),
        (
            "takes the value where the drag lacks a format",
            |drag| {
                ask(drag, &TransferFormat::Html, 5);
                assert!(drag.value::<String>().is_some());
            },
            Taken,
        ),
    ];
    let items = || {
        vec![
            DragItem::new()
                .with_value("payload".to_owned())
                .with_text("hello"),
        ]
    };
    let nothing: fn(&DragView<'_>) -> Option<DragFetch> = |_| None;
    let takes = takes.map(|(what, take, conclusion)| (what, nothing, take, conclusion));
    let lacks: fn(&DragView<'_>) = |drag| ask(drag, &TransferFormat::Html, 5);
    let hovers = hovers.map(|(what, enter, conclusion)| (what, enter, lacks, conclusion));
    for (what, enter, take, conclusion) in takes.into_iter().chain(hovers) {
        let outcome = match conclusion {
            Taken => DragOutcome::Dropped { action: MOVE },
            Failed => DragOutcome::Cancelled,
        };
        let register = |f: &Fixture| {
            let slot = Rc::new(DropReceiverSlot(Rc::new(Takes {
                enter,
                take,
                held: RefCell::default(),
            })));
            let target = f.dispatch.register_local_payload(slot);
            let target = target.expect("active lane");
            f.probe
                .spots
                .borrow_mut()
                .push((0.0, 100.0, target.clone()));
            target
        };

        in_lane(|f| {
            register(f);
            let session = f.start_with(desktop(), AllowedActions::within(MOVE), None, items());
            assert_eq!(moved(&session, 10.0), MoveOutcome::Tracking(Some(MOVE)));
            assert_eq!(
                session.pointer_released(at(10.0), None),
                Ok(Some(outcome)),
                "released: {what}"
            );
        });

        in_lane(|f| {
            let target = register(f);
            let w = desktop();
            let tracker = flui_interaction::pointer::MouseTracker::new();
            let drag_and_drop = flui_interaction::drag::DragAndDrop::new(
                f.handle.clone(),
                f.presentation,
                Rc::downgrade(&w),
                &tracker,
            );
            let start = drag_and_drop.drag(items(), AllowedActions::within(MOVE));
            let cut = drag_and_drop.hold(start, MOVE).expect("a cut is held");
            let point = DragPoint {
                global: at(10.0),
                local: at(10.0),
                time: None,
            };
            let _ = drag_and_drop.paste(target, point);
            assert_eq!(cut.outcome(), Some(outcome), "pasted: {what}");
        });

        in_lane(|f| {
            register(f);
            let sibling = presentation(2);
            f.owner.attach_presentation(
                sibling,
                WindowId::try_from_raw(2).expect("a nonzero window id"),
                f.hit.clone(),
            );
            let session = f.start_with(desktop(), AllowedActions::within(MOVE), None, items());
            assert_eq!(moved(&session, 150.0), MoveOutcome::Escalating);
            // The OS holds the session while the parts of its request live.
            let session_at_os = enter_one(f);
            let offer = f.offer_for(&session_at_os);
            let id = offer.id();
            let position = Some(Point::new(5.0, 5.0));
            for event in [
                DragDropEvent::Entered {
                    offer,
                    allowed: MOVE,
                    position,
                },
                DragDropEvent::Dropped {
                    id,
                    action: MOVE,
                    position,
                },
            ] {
                f.deliver(sibling, event);
            }
            assert_eq!(
                *f.source.conclusions.borrow(),
                [conclusion],
                "through the OS: {what}"
            );
        });
    }
}

/// Two receivers lie under the drop, and the outer one asked for the data as the drag entered it.
/// The inner one takes the drop, so what became of the outer's request, or of the outer itself, is
/// not held against it.
fn a_drop_is_judged_by_the_receiver_that_took_it() {
    for (what, leaves, ends) in [
        ("the outer's is refused", None, Ends::Refused),
        ("the outer lets go", None, Ends::Dropped),
        (
            "the outer fails to leave",
            Some("leave failure"),
            Ends::Served,
        ),
    ] {
        in_lane(|f| {
            let taker = |on_entry| {
                Rc::new(Taker {
                    on_entry,
                    at_drop: 0,
                    panics: false,
                    lacks_format: false,
                    leaves: Cell::new(None),
                    fetches: RefCell::default(),
                })
            };
            let (inner, outer) = (taker(0), taker(1));
            outer.leaves.set(leaves);
            for receiver in [inner, outer.clone()] {
                let slot = Rc::new(DropReceiverSlot(receiver));
                let target = f.dispatch.register_local_payload(slot);
                let target = target.expect("active lane");
                f.probe.spots.borrow_mut().push((0.0, 100.0, target));
            }
            let offer = f.text_offer();
            let id = offer.id();
            let position = Some(Point::new(5.0, 5.0));
            f.deliver(
                f.presentation,
                DragDropEvent::Entered {
                    offer,
                    allowed: COPY,
                    position,
                },
            );
            let dropped = catch_unwind(AssertUnwindSafe(|| {
                f.deliver(
                    f.presentation,
                    DragDropEvent::Dropped {
                        id,
                        action: COPY,
                        position,
                    },
                );
            }));
            assert_eq!(dropped.is_err(), leaves.is_some(), "{what}");
            outer.end(&f.source, &[ends]);
            f.owner.tick(EventTime::from_nanos(1));
            assert_eq!(
                *f.source.conclusions.borrow(),
                [DropConclusion::Taken],
                "{what}"
            );
        });
    }
}

/// A receiver takes over the ticket of one that asked for the data as the drag entered it, and takes
/// the drop. How that request ended before the drop says nothing of the new one, and neither does
/// its data. One still unanswered at the drop may be what the new one waits for too, so where it ends
/// without its data the drop is done only if the new one was given something of its own.
fn a_receiver_is_told_apart_from_the_one_it_replaced() {
    use DropConclusion::{Failed, Taken};

    let rows = [
        // How the first one's request ends, whether before the drop, what the new one asks for as it
        // takes the drop (a format the drag lacks, the text) and how the drop ended.
        (Ends::Served, true, false, 0, Taken),
        (Ends::Refused, true, false, 0, Taken),
        (Ends::Dropped, true, false, 0, Taken),
        (Ends::Served, true, true, 0, Failed),
        (Ends::Served, false, false, 0, Taken),
        (Ends::Refused, false, false, 0, Failed),
        (Ends::Dropped, false, false, 0, Failed),
        (Ends::Served, false, true, 0, Failed),
        (Ends::Refused, false, false, 1, Taken),
        (Ends::Dropped, false, false, 1, Taken),
    ];
    for (ends, ends_before_the_drop, lacks_format, at_drop, conclusion) in rows {
        // The hover leaves the window and comes back between the two receivers, or stays.
        for comes_back in [false, true] {
            in_lane(|f| {
                let taker = |on_entry, at_drop, lacks_format| {
                    Rc::new(Taker {
                        on_entry,
                        at_drop,
                        panics: false,
                        lacks_format,
                        leaves: Cell::new(None),
                        fetches: RefCell::default(),
                    })
                };
                let first = taker(1, 0, false);
                let second = taker(0, at_drop, lacks_format);
                let slot = Rc::new(DropReceiverSlot(first.clone()));
                let target = f.dispatch.register_local_payload(slot);
                let target = target.expect("active lane");
                f.probe
                    .spots
                    .borrow_mut()
                    .push((0.0, 100.0, target.clone()));
                let offer = f.text_offer();
                let id = offer.id();
                let at = Point::new(5.0, 5.0);
                let enters = |offer: &DataTransferOffer| DragDropEvent::Entered {
                    offer: offer.clone(),
                    allowed: COPY,
                    position: Some(at),
                };
                f.deliver(f.presentation, enters(&offer));
                if ends_before_the_drop && !comes_back {
                    first.end(&f.source, &[ends]);
                }
                if comes_back {
                    f.deliver(f.presentation, DragDropEvent::Exited { id });
                }
                f.dispatch
                    .replace_local_payload(target, Rc::new(DropReceiverSlot(second.clone())))
                    .expect("active lane");
                if comes_back {
                    f.deliver(f.presentation, enters(&offer));
                    // Unanswered as the drag came back: an offer that no window hovers and that
                    // nobody asks anything of is forgotten.
                    if ends_before_the_drop {
                        first.end(&f.source, &[ends]);
                    }
                }
                for event in [
                    DragDropEvent::Moved {
                        id,
                        allowed: COPY,
                        position: at,
                    },
                    DragDropEvent::Dropped {
                        id,
                        action: COPY,
                        position: Some(at),
                    },
                ] {
                    f.deliver(f.presentation, event);
                }
                if !ends_before_the_drop {
                    first.end(&f.source, &[ends]);
                }
                second.end(&f.source, &vec![Ends::Served; at_drop]);
                f.owner.tick(EventTime::from_nanos(1));
                assert_eq!(
                    *f.source.conclusions.borrow(),
                    [conclusion],
                    "{ends:?}, before the drop: {ends_before_the_drop}, then lacks a format: \
                     {lacks_format}, asks: {at_drop}, comes back: {comes_back}"
                );
            });
        }
    }
}

/// The runtime stops with a drop another window still reads and an offer that hovers: the OS hears
/// that the drop failed, and only of it, whatever ends later. A source waiting on the drop would
/// wait until the OS gave up otherwise.
fn a_runtime_that_stops_tells_how_its_drops_stand() {
    in_lane(|f| {
        let (id, fetch) = dropped_while_fetching_elsewhere(f);
        f.deliver(
            f.presentation,
            DragDropEvent::Entered {
                offer: f.text_offer(),
                allowed: COPY,
                position: Some(Point::new(5.0, 5.0)),
            },
        );
        f.owner.stop();
        assert_eq!(*f.source.concluded.borrow(), [id]);
        assert_eq!(*f.source.conclusions.borrow(), [DropConclusion::Failed]);
        assert_eq!(count(&f.log, "A:left"), 1, "{:?}", logged(&f.log));

        drop(fetch);
        f.owner.stop();
        f.owner.tick(time_at(0));
        assert_eq!(*f.source.concluded.borrow(), [id], "concluded once");
        assert_eq!(f.owner.next_deadline(), None);
    });

    // The other window lets go of its request just before the stop, so the drop is over by then:
    // its target asked for nothing, and it is told as done, whether or not a window is left whose
    // end would tell it.
    for windows_closed_before in [false, true] {
        in_lane(|f| {
            let slot = Rc::new(DropReceiverSlot(Rc::new(Taker {
                on_entry: 0,
                at_drop: 0,
                panics: false,
                lacks_format: false,
                leaves: Cell::new(None),
                fetches: RefCell::default(),
            })));
            let target = f.dispatch.register_local_payload(slot);
            let target = target.expect("active lane");
            f.probe.spots.borrow_mut().push((0.0, 50.0, target));
            let (id, fetch) = dropped_on_a_target_while_fetching_elsewhere(f);
            if windows_closed_before {
                for window in [presentation(2), f.presentation] {
                    f.owner.detach_presentation(window);
                }
                assert!(f.source.concluded.borrow().is_empty(), "still read");
            }
            drop(fetch);
            f.owner.stop();
            assert_eq!(*f.source.concluded.borrow(), [id]);
            assert_eq!(
                *f.source.conclusions.borrow(),
                [DropConclusion::Taken],
                "windows closed before: {windows_closed_before}"
            );
        });
    }
}

/// The OS drops an offer no window of the runtime holds a hover of, as when the window closed under
/// it: nobody takes the drop, and the OS hears so rather than wait.
fn a_drop_whose_hover_is_gone_fails() {
    in_lane(|f| {
        let offer = f.text_offer();
        let id = offer.id();
        f.deliver(
            f.presentation,
            DragDropEvent::Dropped {
                id,
                action: MOVE,
                position: None,
            },
        );
        assert_eq!(*f.source.concluded.borrow(), [id]);
        assert_eq!(*f.source.conclusions.borrow(), [DropConclusion::Failed]);
    });
}

/// Accepts a move, and panics taking the drop.
struct FailingTake;

impl DropReceiver for FailingTake {
    fn drag_entered(&self, _: &DragView<'_>, _: DragPoint) -> DropFeedback {
        DropFeedback { accept: Some(MOVE) }
    }
    fn drag_moved(&self, _: &DragView<'_>, _: DragPoint) -> DropFeedback {
        DropFeedback { accept: Some(MOVE) }
    }
    fn drag_left(&self, _: &DragView<'_>) {}
    fn dropped(&self, _: &DragView<'_>, _: DragPoint, _: TransferActions) {
        panic!("take failure");
    }
}

/// A held cut is pasted into a receiver that panics taking it: the cut ends
/// cancelled, as a drop whose receiver failed does, and a second paste cannot
/// move it again.
fn a_paste_whose_receiver_panics_ends_the_held_cut() {
    in_lane(|f| {
        let target = f
            .dispatch
            .register_local_payload(Rc::new(DropReceiverSlot(Rc::new(FailingTake))))
            .expect("active lane");
        let w = desktop();
        let tracker = flui_interaction::pointer::MouseTracker::new();
        let drag_and_drop = flui_interaction::drag::DragAndDrop::new(
            f.handle.clone(),
            f.presentation,
            Rc::downgrade(&w),
            &tracker,
        );
        let start = drag_and_drop
            .drag(
                vec![DragItem::new().with_value("payload".to_owned())],
                AllowedActions::within(MOVE),
            )
            .observer(Rc::new(Observer(Rc::clone(&f.log))));
        let cut = drag_and_drop.hold(start, MOVE).expect("a cut is held");
        let point = DragPoint {
            global: at(10.0),
            local: at(10.0),
            time: None,
        };
        let pasted = catch_unwind(AssertUnwindSafe(|| {
            drag_and_drop.paste(target.clone(), point)
        }));
        assert!(pasted.is_err(), "the receiver's panic reaches the caller");
        assert_eq!(cut.outcome(), Some(DragOutcome::Cancelled));
        assert_eq!(
            drag_and_drop.paste(target, point),
            None,
            "nothing is held any more"
        );
        assert_eq!(
            logged(&f.log)
                .iter()
                .filter(|line| line.starts_with("observer:ended"))
                .count(),
            1,
            "the source hears the end once"
        );
    });
}

/// Panics hearing a session end.
struct FailingObserver;

impl DragObserver for FailingObserver {
    fn ended(&self, _: DragOutcome) {
        panic!("observer failure");
    }
}

/// A cancel whose receiver fails to leave and whose observer then fails to
/// hear the end reports the receiver's failure, the first one.
fn a_cancel_whose_observer_panics_keeps_the_first_failure() {
    in_lane(|f| {
        let spot = f.spot("P", 0.0, 100.0, Some(COPY));
        *spot.on_leave.borrow_mut() = Some(Box::new(|| panic!("receiver leave failure")));
        let w = desktop();
        f.windows.borrow_mut().push(Rc::clone(&w));
        let session = f
            .handle
            .start(
                DragStart::new(
                    f.presentation,
                    vec![DragItem::new().with_value("payload".to_owned())],
                    AllowedActions::within(COPY),
                )
                .window(Rc::downgrade(&w))
                .hit_test(f.hit.clone())
                .observer(Rc::new(FailingObserver)),
            )
            .expect("a valid drag starts");
        moved(&session, 10.0);
        let payload = catch_unwind(AssertUnwindSafe(|| session.cancel()))
            .expect_err("the failure reaches the caller");
        assert_eq!(
            payload.downcast_ref::<&str>(),
            Some(&"receiver leave failure"),
            "the first failure is the one reported"
        );
        assert_eq!(session.stage(), Ok(DragStage::Concluded));
    });
}

/// The window an OS drop landed in closes while a request made from the drop
/// is outstanding: the offer is concluded then, once.
fn closing_the_window_that_took_a_drop_waits_for_its_fetch() {
    in_lane(|f| {
        let target = Rc::new(Spot {
            name: "T",
            log: Rc::clone(&f.log),
            answer: Cell::new(Some(COPY)),
            on_enter: RefCell::new(None),
            on_leave: RefCell::new(None),
            spring: None,
            scopes: RefCell::default(),
            values: RefCell::default(),
            fetch_text: true,
            fetched: RefCell::default(),
            on_spring: RefCell::new(None),
            on_autoscroll: RefCell::new(None),
            on_drop: RefCell::new(None),
        });
        f.register(&target, 0.0, 100.0);
        let offer = f.text_offer();
        let id = offer.id();
        let here = Some(Point::new(5.0, 5.0));
        f.deliver(
            f.presentation,
            DragDropEvent::Entered {
                offer,
                allowed: COPY,
                position: here,
            },
        );
        f.deliver(
            f.presentation,
            DragDropEvent::Dropped {
                id,
                action: COPY,
                position: here,
            },
        );
        assert!(
            f.source.concluded.borrow_mut().is_empty(),
            "a fetch is outstanding"
        );
        f.owner.detach_presentation(f.presentation);
        assert!(
            f.source.concluded.borrow_mut().is_empty(),
            "the fetch its window made is still outstanding"
        );
        drop(
            target
                .fetched
                .borrow_mut()
                .pop()
                .expect("a request was made"),
        );
        f.owner.tick(EventTime::from_nanos(1));
        assert_eq!(
            *f.source.concluded.borrow_mut(),
            [id],
            "concluded once it resolves"
        );
        assert_eq!(
            *f.source.conclusions.borrow(),
            [DropConclusion::Failed],
            "the target went without the text"
        );
        f.owner.tick(EventTime::from_nanos(2));
        assert_eq!(*f.source.concluded.borrow_mut(), [id], "concluded once");
    });
}

// --- the value stays in the source runtime ---------------------------------------------------------

fn value_is_redeemed_only_in_source_runtime() {
    let lane_a = InteractionLane::try_new().expect("lane");
    let lane_b = InteractionLane::try_new().expect("lane");
    let a = Fixture::in_runtime(&lane_a, 1, nonce());
    let b = Fixture::in_runtime(&lane_b, 2, nonce());
    let sibling = presentation(7);
    b.owner.attach_presentation(
        sibling,
        WindowId::try_from_raw(7).expect("a nonzero window id"),
        b.hit.clone(),
    );

    let (request, session) = lane_a.enter(|| {
        let w = desktop();
        let session = a.start_with(
            Rc::clone(&w),
            AllowedActions::new(MOVE, COPY),
            None,
            vec![
                DragItem::new()
                    .with_value("secret".to_owned())
                    .with_text("hello"),
            ],
        );
        assert_eq!(moved(&session, 150.0), MoveOutcome::Escalating);
        let request = enter_one(&a);
        drop(w);
        (request, session)
    });
    assert_eq!(request.terms.representations().len(), 2);
    let offer = a.offer_for(&request);
    // The OS holds the end hook until the drag ends.
    let OsDragParts {
        mut provider,
        on_end,
        ..
    } = request;

    lane_b.enter(|| {
        let target = Rc::new(Spot {
            name: "B",
            log: Rc::clone(&b.log),
            answer: Cell::new(Some(COPY)),
            on_enter: RefCell::new(None),
            on_leave: RefCell::new(None),
            spring: None,
            scopes: RefCell::default(),
            values: RefCell::default(),
            fetch_text: true,
            fetched: RefCell::default(),
            on_spring: RefCell::new(None),
            on_autoscroll: RefCell::new(None),
            on_drop: RefCell::new(None),
        });
        b.register(&target, 0.0, 100.0);
        let id = offer.id();
        b.deliver(
            sibling,
            DragDropEvent::Entered {
                offer,
                allowed: COPY | MOVE,
                position: Some(Point::new(5.0, 5.0)),
            },
        );
        assert_eq!(
            *target.values.borrow(),
            [None],
            "another runtime redeems no value"
        );
        assert_eq!(*target.scopes.borrow(), [DragScope::OtherRuntime]);

        // Its serialized representations are all it has: the text is asked of the OS,
        // which asks the source runtime's provider.
        let (asked, index, completer) = b
            .source
            .requests
            .borrow_mut()
            .pop()
            .expect("the text was requested");
        assert_eq!((asked, index), (id, RepresentationIndex(0)));
        completer.complete(provider(index));
        let fetch = target
            .fetched
            .borrow_mut()
            .pop()
            .expect("a request was made");
        let mut fetch = std::pin::pin!(fetch);
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        let std::task::Poll::Ready(Ok(TransferPayload::Text(text))) =
            fetch.as_mut().poll(&mut context)
        else {
            panic!("the text was delivered");
        };
        assert_eq!(text, "hello");
        let identity = provider(RepresentationIndex(1)).expect("identity");
        assert!(matches!(identity, TransferPayload::Custom { .. }));
    });
    assert!(a.owner.is_live(session.key().expect("key")));
    assert!(
        !b.owner.is_live(session.key().expect("key")),
        "the other runtime's table does not hold the session"
    );
    drop(on_end);
}

// --- reentrancy and containment ----------------------------------------------------------------------

fn a_receiver_that_cancels_the_session_while_entered_still_leaves_once() {
    in_lane(|f| {
        let spot = f.spot("R", 0.0, 100.0, Some(COPY));
        let w = desktop();
        let session = Rc::new(f.start(Rc::clone(&w), AllowedActions::within(COPY)));
        let again = Rc::clone(&session);
        *spot.on_enter.borrow_mut() = Some(Box::new(move || {
            again.cancel().expect("live while it runs");
        }));
        moved(&session, 10.0);
        let log = logged(&f.log);
        assert_eq!(log.iter().filter(|l| *l == "R:enter").count(), 1, "{log:?}");
        assert_eq!(log.iter().filter(|l| *l == "R:left").count(), 1, "{log:?}");
        assert_eq!(session.stage(), Ok(DragStage::Concluded));
        let enter = log.iter().position(|l| l == "R:enter").expect("entered");
        let left = log.iter().position(|l| l == "R:left").expect("left");
        assert!(enter < left, "leave follows enter: {log:?}");
    });
}

/// A receiver panics in the hover update an OS drop carries: the drop still
/// runs, every receiver entered hears its end, the OS hears the target is
/// done, and then the panic propagates.
fn a_panicking_hover_before_an_os_drop_still_concludes_it() {
    in_lane(|f| {
        let _a = f.spot("A", 0.0, 50.0, Some(COPY));
        let b = f.spot("B", 50.0, 100.0, Some(COPY));
        *b.on_enter.borrow_mut() = Some(Box::new(|| panic!("hover failure")));
        let offer = f.text_offer();
        let id = offer.id();
        f.deliver(
            f.presentation,
            DragDropEvent::Entered {
                offer,
                allowed: COPY,
                position: Some(Point::new(5.0, 5.0)),
            },
        );
        let dropped = catch_unwind(AssertUnwindSafe(|| {
            f.deliver(
                f.presentation,
                DragDropEvent::Dropped {
                    id,
                    action: COPY,
                    position: Some(Point::new(80.0, 5.0)),
                },
            );
        }));
        assert!(dropped.is_err(), "the receiver's panic reaches the caller");
        assert!(
            logged(&f.log).contains(&"B:left".to_owned()),
            "the receiver entered by the drop's move hears its end: {:?}",
            logged(&f.log)
        );
        assert_eq!(
            *f.source.concluded.borrow_mut(),
            [id],
            "the offer is concluded"
        );
        assert_eq!(
            f.source.feedback.borrow_mut().last(),
            Some(&(id, DropFeedback { accept: None })),
            "the OS hears that nothing accepts the failed hover"
        );
    });
}

fn a_panicking_receiver_does_not_strand_the_others() {
    in_lane(|f| {
        let first = f.spot("P", 0.0, 100.0, Some(COPY));
        let _second = f.spot("Q", 0.0, 100.0, Some(COPY));
        let w = desktop();
        let session = f.start(Rc::clone(&w), AllowedActions::within(COPY));
        moved(&session, 10.0);
        *first.on_leave.borrow_mut() = Some(Box::new(|| panic!("receiver leave failure")));
        let result = catch_unwind(AssertUnwindSafe(|| session.cancel()));
        assert!(result.is_err(), "the first failure reaches the caller");
        let log = logged(&f.log);
        assert!(
            log.contains(&"Q:left".to_owned()),
            "the other receiver still left: {log:?}"
        );
        assert_eq!(session.stage(), Ok(DragStage::Concluded));
    });
}

// --- spring-loading hook -------------------------------------------------------------------------------

fn spring_loading_hook_fires_once_per_hover() {
    in_lane(|f| {
        let spot = Rc::new(Spot {
            name: "F",
            log: Rc::clone(&f.log),
            answer: Cell::new(Some(COPY)),
            on_enter: RefCell::new(None),
            on_leave: RefCell::new(None),
            spring: Some(SpringLoading {
                delay: Duration::from_millis(100),
            }),
            scopes: RefCell::default(),
            values: RefCell::default(),
            fetch_text: false,
            fetched: RefCell::default(),
            on_spring: RefCell::new(None),
            on_autoscroll: RefCell::new(None),
            on_drop: RefCell::new(None),
        });
        f.register(&spot, 0.0, 50.0);
        let w = desktop();
        let session = f.start(Rc::clone(&w), AllowedActions::within(COPY));
        let t = |ms: u64| EventTime::from_nanos(1_000_000_000 + ms * 1_000_000);
        session.pointer_moved(at(10.0), Some(t(0))).expect("live");
        assert_eq!(f.owner.next_deadline(), Some(t(100)));
        f.owner.tick(t(50));
        f.owner.tick(t(100));
        f.owner.tick(t(500));
        let springs = |log: &Log| log.borrow().iter().filter(|l| *l == "F:spring").count();
        assert_eq!(springs(&f.log), 1, "once per hover, however long it lasts");
        assert_eq!(f.owner.next_deadline(), None);
        // Leaving and returning is a new hover.
        session.pointer_moved(at(80.0), Some(t(600))).expect("live");
        session.pointer_moved(at(10.0), Some(t(700))).expect("live");
        f.owner.tick(t(750));
        assert_eq!(springs(&f.log), 1);
        f.owner.tick(t(800));
        assert_eq!(springs(&f.log), 2);
    });
}

// --- in-window drags keep every other contact --------------------------------------------------------

fn in_window_drag_keeps_second_finger_and_pen() {
    let lane = InteractionLane::try_new().expect("lane");
    let f = Fixture::new(&lane);
    let binding = GestureBinding::new();
    lane.enter(|| {
        let w = desktop();
        let session: Rc<RefCell<Option<DragSession>>> = Rc::default();
        let captured = Rc::new(RefCell::new(Vec::new()));
        let seen: Rc<RefCell<Vec<String>>> = Rc::default();

        let (starter, held, ses) = (f.handle.clone(), Rc::clone(&captured), Rc::clone(&session));
        let (hit, window, presentation) = (f.hit.clone(), Rc::clone(&w), f.presentation);
        let source = f
            .dispatch
            .register_pointer(move |dispatch| match dispatch.global {
                PointerEvent::Down(press) => {
                    let capture = dispatch.capture().expect("a real Down");
                    let began = starter.start(
                        DragStart::new(
                            presentation,
                            vec![DragItem::new().with_value(0_u8)],
                            AllowedActions::within(MOVE),
                        )
                        .pointer(press.pointer)
                        .window(Rc::downgrade(&window))
                        .hit_test(hit.clone())
                        .capture(capture),
                    );
                    *ses.borrow_mut() = Some(began.expect("starts"));
                    held.borrow_mut().push("down");
                }
                PointerEvent::Move(motion) => {
                    let position = motion.current().position.get();
                    ses.borrow()
                        .as_ref()
                        .expect("started")
                        .pointer_moved(Offset::new(position.x, position.y), None)
                        .expect("live");
                    held.borrow_mut().push("move");
                }
                _ => {}
            })
            .expect("source handler");
        let log = Rc::clone(&seen);
        let bystander = f
            .dispatch
            .register_pointer(move |dispatch| {
                log.borrow_mut().push(format!(
                    "{:?}",
                    flui_interaction::gesture::pointer_event_kind(dispatch.local)
                ));
            })
            .expect("bystander handler");
        let path_of = |target| {
            let mut path = HitTestResult::new();
            path.add(HitTestEntry::new(RenderId::new(1)).pointer_target(target));
            path
        };
        let finger = PointerId::try_from(1_u64).expect("pointer");
        let second = PointerId::try_from(2_u64).expect("pointer");
        let pen = PointerId::try_from(3_u64).expect("pointer");

        let down = make_down_event_for_id(finger, at(10.0), PointerKind::Touch).expect("down");
        let down_hit = source.clone();
        binding.handle_pointer_event(&down, move |_| path_of(down_hit));
        for x in [20.0, 30.0] {
            let motion = make_move_event_for_id(finger, at(x), PointerKind::Touch).expect("move");
            let move_hit = source.clone();
            binding.handle_pointer_event(&motion, move |_| path_of(move_hit));
            binding.flush_pending_input();
        }
        let started = take_started();
        assert!(started.is_empty(), "an in-window drag starts no OS session");
        let drag_stage = session.borrow().as_ref().expect("session").stage();
        assert_eq!(drag_stage, Ok(DragStage::InWindow));

        // A second finger and a pen are ordinary contacts while the first drags.
        let touch = make_down_event_for_id(second, at(70.0), PointerKind::Touch).expect("down");
        let touch_hit = bystander.clone();
        binding.handle_pointer_event(&touch, move |_| path_of(touch_hit));
        let lift = make_up_event_for_id(second, at(70.0), PointerKind::Touch).expect("up");
        let lift_hit = bystander.clone();
        binding.handle_pointer_event(&lift, move |_| path_of(lift_hit));
        let tip = PointerKind::Pen { tool: PenTool::Tip };
        let pen_down = make_down_event_for_id(pen, at(60.0), tip).expect("pen");
        let pen_down_hit = bystander.clone();
        binding.handle_pointer_event(&pen_down, move |_| path_of(pen_down_hit));
        let pen_up = make_up_event_for_id(pen, at(60.0), tip).expect("pen");
        binding.handle_pointer_event(&pen_up, move |_| path_of(bystander));
        assert_eq!(
            seen.borrow().len(),
            4,
            "second finger and pen reached their own target"
        );

        let drag_stage = session.borrow().as_ref().expect("session").stage();
        assert_eq!(drag_stage, Ok(DragStage::InWindow), "still the same drag");
        assert!(take_started().is_empty());
        let end = make_up_event_for_id(finger, at(30.0), PointerKind::Touch).expect("up");
        binding.handle_pointer_event(&end, move |_| path_of(source));
        drop(w);
    });
}

// --- hover deadlines, registrations and competing drags ---------------------------------------------

/// `ms` milliseconds into the event timeline.
fn time_at(ms: u64) -> EventTime {
    EventTime::from_nanos(1_000_000_000 + ms * 1_000_000)
}

fn count(log: &Log, entry: &str) -> usize {
    log.borrow().iter().filter(|line| *line == entry).count()
}

fn spring(ms: u64) -> SpringLoading {
    SpringLoading {
        delay: Duration::from_millis(ms),
    }
}

fn an_undated_hover_still_comes_due() {
    in_lane(|f| {
        let _spot = f.spring_spot("U", 0.0, 100.0, Some(COPY), Some(spring(100)));
        // An OS drag carries no event time.
        f.deliver(
            f.presentation,
            DragDropEvent::Entered {
                offer: f.text_offer(),
                allowed: COPY,
                position: Some(Point::new(5.0, 5.0)),
            },
        );
        assert_eq!(
            f.owner.next_deadline(),
            Some(EventTime::from_nanos(0)),
            "an undated hover asks for a turn at once"
        );
        f.owner.tick(time_at(0));
        assert_eq!(
            f.owner.next_deadline(),
            Some(time_at(100)),
            "that turn stamped the hover"
        );
        f.owner.tick(time_at(100));
        assert_eq!(count(&f.log, "U:spring"), 1);

        // An in-window move without a time is the same.
        let session = f.start(desktop(), AllowedActions::within(COPY));
        session.pointer_moved(at(10.0), None).expect("live");
        assert_eq!(f.owner.next_deadline(), Some(EventTime::from_nanos(0)));
    });
}

fn a_held_hover_spring_loads_only_once_released() {
    in_lane(|f| {
        let _spot = f.spring_spot("W", 0.0, 100.0, Some(COPY), Some(spring(100)));
        let offer = f.text_offer();
        let id = offer.id();
        f.deliver(
            f.presentation,
            DragDropEvent::Entered {
                offer,
                allowed: COPY,
                position: Some(Point::new(5.0, 5.0)),
            },
        );
        f.owner.tick(time_at(0));
        assert_eq!(f.owner.next_deadline(), Some(time_at(100)));
        let returned = f.owner.hold(
            f.presentation,
            DragDropEvent::Moved {
                id,
                allowed: COPY,
                position: Point::new(6.0, 6.0),
            },
        );
        assert!(returned.is_none(), "a move is held");
        assert_eq!(
            f.owner.next_deadline(),
            None,
            "a held hover asks for no turn"
        );
        f.owner.tick(time_at(500));
        assert_eq!(count(&f.log, "W:spring"), 0, "{:?}", logged(&f.log));
        f.release(f.presentation);
        assert_eq!(f.owner.held_count(f.presentation), 0);
        f.owner.tick(time_at(600));
        f.owner.tick(time_at(1000));
        assert_eq!(
            count(&f.log, "W:spring"),
            1,
            "the released hover comes due again: {:?}",
            logged(&f.log)
        );
    });
}

fn a_receiver_removed_mid_hover_leaves_once_and_takes_no_drop() {
    in_lane(|f| {
        let gone = f.unregistered("G", Some(COPY), Some(spring(100)));
        let ticket = f.register(&gone, 0.0, 100.0);
        let session = f.start(desktop(), AllowedActions::within(COPY));
        assert_eq!(
            session.pointer_moved(at(10.0), Some(time_at(0))),
            Ok(MoveOutcome::Tracking(Some(COPY)))
        );
        f.dispatch
            .unregister_local_payload(ticket)
            .expect("registered");
        f.owner.tick(time_at(100));
        assert_eq!(count(&f.log, "G:left"), 1, "{:?}", logged(&f.log));
        assert_eq!(
            count(&f.log, "G:spring"),
            0,
            "an unmounted receiver never spring-loads"
        );
        assert_eq!(
            session.pointer_released(at(10.0), None),
            Ok(Some(DragOutcome::Cancelled))
        );
        assert_eq!(
            count(&f.log, "G:left"),
            1,
            "one leave: {:?}",
            logged(&f.log)
        );

        // An OS drop that names no position, after its accepting receiver went away.
        let target = f.unregistered("H", Some(COPY), None);
        let ticket = f.register(&target, 0.0, 100.0);
        let offer = f.text_offer();
        let id = offer.id();
        f.deliver(
            f.presentation,
            DragDropEvent::Entered {
                offer,
                allowed: COPY,
                position: Some(Point::new(5.0, 5.0)),
            },
        );
        f.dispatch
            .unregister_local_payload(ticket)
            .expect("registered");
        f.owner.tick(time_at(200));
        assert_eq!(
            f.source.feedback.borrow_mut().last(),
            Some(&(id, DropFeedback { accept: None })),
            "the OS hears that nothing accepts"
        );
        f.deliver(
            f.presentation,
            DragDropEvent::Dropped {
                id,
                action: COPY,
                position: None,
            },
        );
        assert_eq!(count(&f.log, "H:dropped COPY"), 0, "{:?}", logged(&f.log));
        assert_eq!(count(&f.log, "H:left"), 1);
        assert_eq!(*f.source.concluded.borrow_mut(), [id]);

        // Gone between the last move and the drop, with no turn between them.
        let late = f.unregistered("K", Some(COPY), None);
        let ticket = f.register(&late, 0.0, 100.0);
        let offer = f.text_offer();
        let id = offer.id();
        f.deliver(
            f.presentation,
            DragDropEvent::Entered {
                offer,
                allowed: COPY,
                position: Some(Point::new(5.0, 5.0)),
            },
        );
        f.dispatch
            .unregister_local_payload(ticket)
            .expect("registered");
        f.deliver(
            f.presentation,
            DragDropEvent::Dropped {
                id,
                action: COPY,
                position: None,
            },
        );
        assert_eq!(count(&f.log, "K:dropped COPY"), 0, "{:?}", logged(&f.log));
        assert_eq!(count(&f.log, "K:left"), 1);

        // Unmounted by a build, with no turn before the OS resolves a drop: the answer is
        // withdrawn when the build ends, so the OS never resolves a drop from it.
        let built_away = f.unregistered("B", Some(COPY), None);
        let ticket = f.register(&built_away, 0.0, 100.0);
        let offer = f.text_offer();
        let id = offer.id();
        f.deliver(
            f.presentation,
            DragDropEvent::Entered {
                offer,
                allowed: COPY,
                position: Some(Point::new(5.0, 5.0)),
            },
        );
        assert_eq!(
            f.source.feedback.borrow_mut().last(),
            Some(&(id, DropFeedback { accept: Some(COPY) }))
        );
        f.dispatch
            .unregister_local_payload(ticket)
            .expect("registered");
        f.owner.withdraw_unregistered_answers();
        assert_eq!(
            f.source.feedback.borrow_mut().last(),
            Some(&(id, DropFeedback { accept: None })),
            "the OS hears that nothing accepts as soon as the build ends"
        );
        assert_eq!(
            count(&f.log, "B:left"),
            0,
            "the receiver leaves at the next tick"
        );
        f.owner.tick(time_at(300));
        assert_eq!(count(&f.log, "B:left"), 1);
    });
}

/// Two drags whose receiver a build unmounts, and telling the OS about the first fails: the
/// second's answer is still withdrawn, and the failure propagates after it.
fn a_withdrawal_that_fails_still_withdraws_the_other_answers() {
    in_lane(|f| {
        let gone = f.unregistered("G", Some(COPY), None);
        let ticket = f.register(&gone, 0.0, 100.0);
        let mut ids = Vec::new();
        for _ in 0..2 {
            let offer = f.text_offer();
            ids.push(offer.id());
            f.deliver(
                f.presentation,
                DragDropEvent::Entered {
                    offer,
                    allowed: COPY,
                    position: Some(Point::new(5.0, 5.0)),
                },
            );
        }
        f.dispatch
            .unregister_local_payload(ticket)
            .expect("registered");
        f.source
            .fail_feedback
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let failure = catch_unwind(AssertUnwindSafe(|| f.owner.withdraw_unregistered_answers()))
            .expect_err("telling the OS fails");
        assert_eq!(
            flui_foundation::panic::payload_text(failure.as_ref()),
            Some("feedback failure")
        );
        let feedback = f.source.feedback.borrow_mut().clone();
        for id in &ids {
            assert_eq!(
                feedback.iter().rev().find(|(answered, _)| answered == id),
                Some(&(*id, DropFeedback { accept: None })),
                "every drag's answer is withdrawn"
            );
        }
        // The drag whose withdrawal failed is told again after the next build; the other is not.
        let withdrawals = |id: DataTransferId| {
            f.source
                .feedback
                .borrow_mut()
                .iter()
                .filter(|(answered, feedback)| *answered == id && feedback.accept.is_none())
                .count()
        };
        let before = (withdrawals(ids[0]), withdrawals(ids[1]));
        f.owner.withdraw_unregistered_answers();
        assert_eq!(
            (withdrawals(ids[0]), withdrawals(ids[1])),
            (before.0 + 1, before.1),
            "only the failed withdrawal is repeated"
        );
    });
}

/// A receiver goes away without a build, and telling the OS at the tick fails: the next tick
/// tells it again, once.
fn a_withdrawal_that_fails_in_a_tick_is_told_again() {
    in_lane(|f| {
        let gone = f.unregistered("T", Some(COPY), None);
        let ticket = f.register(&gone, 0.0, 100.0);
        let offer = f.text_offer();
        let id = offer.id();
        f.deliver(
            f.presentation,
            DragDropEvent::Entered {
                offer,
                allowed: COPY,
                position: Some(Point::new(5.0, 5.0)),
            },
        );
        f.dispatch
            .unregister_local_payload(ticket)
            .expect("registered");
        let withdrawals = || {
            f.source
                .feedback
                .borrow_mut()
                .iter()
                .filter(|(answered, feedback)| *answered == id && feedback.accept.is_none())
                .count()
        };
        f.source
            .fail_feedback
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let failure = catch_unwind(AssertUnwindSafe(|| f.owner.tick(time_at(10))))
            .expect_err("telling the OS fails");
        assert_eq!(
            flui_foundation::panic::payload_text(failure.as_ref()),
            Some("feedback failure")
        );
        assert_eq!(count(&f.log, "T:left"), 1, "{:?}", logged(&f.log));
        assert_eq!(withdrawals(), 1);
        assert_eq!(
            f.owner.next_deadline(),
            Some(EventTime::from_nanos(0)),
            "an owed withdrawal asks for the next turn at once"
        );
        f.owner.tick(time_at(20));
        assert_eq!(withdrawals(), 2, "the failed withdrawal is told again");
        f.owner.tick(time_at(30));
        f.owner.withdraw_unregistered_answers();
        assert_eq!(withdrawals(), 2, "and only once it was heard");
        assert_ne!(f.owner.next_deadline(), Some(EventTime::from_nanos(0)));
    });
}

/// A withdrawal fails, then the move after it fails to reach the OS too: the withdrawal is still
/// owed, and the next build tells the OS.
fn a_move_the_os_never_heard_keeps_the_withdrawal_owed() {
    in_lane(|f| {
        let gone = f.unregistered("M", Some(COPY), None);
        let ticket = f.register(&gone, 0.0, 100.0);
        let offer = f.text_offer();
        let id = offer.id();
        f.deliver(
            f.presentation,
            DragDropEvent::Entered {
                offer,
                allowed: COPY,
                position: Some(Point::new(5.0, 5.0)),
            },
        );
        f.dispatch
            .unregister_local_payload(ticket)
            .expect("registered");
        let fail_next = || {
            f.source
                .fail_feedback
                .store(true, std::sync::atomic::Ordering::SeqCst);
        };
        let withdrawals = || {
            f.source
                .feedback
                .borrow_mut()
                .iter()
                .filter(|(answered, feedback)| *answered == id && feedback.accept.is_none())
                .count()
        };
        fail_next();
        catch_unwind(AssertUnwindSafe(|| f.owner.withdraw_unregistered_answers()))
            .expect_err("telling the OS fails");
        fail_next();
        catch_unwind(AssertUnwindSafe(|| {
            f.deliver(
                f.presentation,
                DragDropEvent::Moved {
                    id,
                    allowed: COPY,
                    position: Point::new(500.0, 500.0),
                },
            );
        }))
        .expect_err("the move's answer fails to reach the OS");
        let before = withdrawals();
        f.owner.withdraw_unregistered_answers();
        assert_eq!(withdrawals(), before + 1, "the withdrawal is still owed");
    });
}

fn a_replaced_registration_is_a_new_receiver() {
    in_lane(|f| {
        let first = f.unregistered("R1", Some(COPY), None);
        let ticket = f.register(&first, 0.0, 100.0);
        let session = f.start(desktop(), AllowedActions::within(COPY));
        moved(&session, 10.0);
        let second = f.unregistered("R2", Some(COPY), None);
        f.dispatch
            .replace_local_payload(ticket, Rc::new(DropReceiverSlot(second)))
            .expect("live ticket");
        moved(&session, 20.0);
        assert_eq!(
            session.pointer_released(at(20.0), None),
            Ok(Some(DragOutcome::Dropped { action: COPY }))
        );
        let receivers: Vec<String> = logged(&f.log)
            .into_iter()
            .filter(|line| line.starts_with('R'))
            .collect();
        assert_eq!(
            receivers,
            [
                "R1:enter",
                "R1:left",
                "R2:enter",
                "R2:move",
                "R2:dropped COPY"
            ],
            "the old receiver left and the new one entered before it moved"
        );
    });
}

fn two_sessions_competing_for_one_target() {
    in_lane(|f| {
        let target = f.spot("T", 0.0, 100.0, Some(COPY));
        let w = desktop();
        let value = |name: &str| vec![DragItem::new().with_value(name.to_owned())];
        let first = f.start_with(
            Rc::clone(&w),
            AllowedActions::within(COPY),
            None,
            value("first"),
        );
        let second = f.start_with(
            Rc::clone(&w),
            AllowedActions::within(COPY),
            None,
            value("second"),
        );
        assert_eq!(moved(&first, 10.0), MoveOutcome::Tracking(Some(COPY)));
        assert_eq!(moved(&second, 20.0), MoveOutcome::Tracking(Some(COPY)));
        assert_eq!(count(&f.log, "T:enter"), 2, "one enter per drag");
        assert_eq!(
            first.pointer_released(at(10.0), None),
            Ok(Some(DragOutcome::Dropped { action: COPY }))
        );
        assert_eq!(
            second.stage(),
            Ok(DragStage::InWindow),
            "the other drag still hovers"
        );
        assert_eq!(count(&f.log, "T:left"), 0);
        assert_eq!(
            second.pointer_released(at(20.0), None),
            Ok(Some(DragOutcome::Dropped { action: COPY }))
        );
        let named = |name: &str| Some(name.to_owned());
        assert_eq!(
            *target.values.borrow(),
            [
                named("first"),
                named("second"),
                named("first"),
                named("second")
            ],
            "each drop carried its own drag's value"
        );
        assert_eq!(count(&f.log, "T:dropped COPY"), 2);
        assert_eq!(count(&f.log, "T:left"), 0, "{:?}", logged(&f.log));
    });
}

fn a_receiver_panicking_in_spring_loading_is_contained() {
    in_lane(|f| {
        let failing = f.spring_spot("P", 0.0, 100.0, Some(COPY), Some(spring(100)));
        let _other = f.spring_spot("Q", 0.0, 100.0, None, Some(spring(100)));
        *failing.on_spring.borrow_mut() = Some(Box::new(|| panic!("spring-load failure")));
        let session = f.start(desktop(), AllowedActions::within(COPY));
        session
            .pointer_moved(at(10.0), Some(time_at(0)))
            .expect("live");
        let result = catch_unwind(AssertUnwindSafe(|| f.owner.tick(time_at(100))));
        assert!(result.is_err(), "the failure reaches the caller");
        assert_eq!(count(&f.log, "P:spring"), 1);
        assert_eq!(
            count(&f.log, "Q:spring"),
            1,
            "the other receiver still spring-loaded"
        );
        assert_eq!(f.owner.next_deadline(), None);
        f.owner.tick(time_at(200));
        assert_eq!(count(&f.log, "P:spring"), 1, "once per hover, even failed");
        // The drag goes on: the next move and the drop.
        assert_eq!(moved(&session, 20.0), MoveOutcome::Tracking(Some(COPY)));
        assert_eq!(
            session.pointer_released(at(20.0), None),
            Ok(Some(DragOutcome::Dropped { action: COPY }))
        );
        assert_eq!(count(&f.log, "P:dropped COPY"), 1);
    });
}

fn a_repeated_offer_keeps_one_hover_and_concurrent_offers_stay_apart() {
    in_lane(|f| {
        let _spot = f.spot("O", 0.0, 100.0, Some(COPY));
        let here = Some(Point::new(5.0, 5.0));
        let offer = f.text_offer();
        let id = offer.id();
        // Announced again, now allowing only a move: the hover is the same one, and it
        // answers from the latest OS-permitted set.
        for allowed in [COPY, MOVE] {
            f.deliver(
                f.presentation,
                DragDropEvent::Entered {
                    offer: offer.clone(),
                    allowed,
                    position: here,
                },
            );
        }
        assert_eq!(
            f.source.feedback.borrow_mut().last(),
            Some(&(id, DropFeedback { accept: None })),
            "a copy-only receiver accepts nothing once the OS allows only a move"
        );
        f.deliver(f.presentation, DragDropEvent::Exited { id });
        assert_eq!(count(&f.log, "O:enter"), 1, "{:?}", logged(&f.log));
        assert_eq!(count(&f.log, "O:left"), 1);

        // Two offers over one window at once (ADR-0211 §5): neither retires the other.
        let (a, b) = (f.text_offer(), f.text_offer());
        let (a_id, b_id) = (a.id(), b.id());
        for offer in [a, b] {
            f.deliver(
                f.presentation,
                DragDropEvent::Entered {
                    offer,
                    allowed: COPY,
                    position: here,
                },
            );
        }
        f.deliver(f.presentation, DragDropEvent::Exited { id: a_id });
        f.deliver(
            f.presentation,
            DragDropEvent::Dropped {
                id: b_id,
                action: COPY,
                position: here,
            },
        );
        assert_eq!(count(&f.log, "O:enter"), 3);
        assert_eq!(count(&f.log, "O:left"), 2);
        assert_eq!(count(&f.log, "O:dropped COPY"), 1);
    });
}

fn autoscroll_frames_ask_innermost_first_until_one_scrolls() {
    in_lane(|f| {
        let frame = Duration::from_nanos(16_666_667);
        let inner = f.spot("I", 0.0, 50.0, None);
        let outer = f.spot("O", 0.0, 100.0, None);
        let inner_scrolls = Rc::new(Cell::new(true));
        let scrolls = Rc::clone(&inner_scrolls);
        *inner.on_autoscroll.borrow_mut() = Some(Box::new(move |_| {
            if scrolls.get() {
                Autoscroll::Scrolling
            } else {
                Autoscroll::Idle
            }
        }));
        *outer.on_autoscroll.borrow_mut() = Some(Box::new(|_| Autoscroll::Idle));
        let frames = |log: &Log| -> Vec<String> {
            log.borrow_mut()
                .drain(..)
                .filter(|line| line.contains("autoscroll"))
                .collect()
        };
        let session = f.start(desktop(), AllowedActions::within(COPY));
        session
            .pointer_moved(at(10.0), Some(time_at(0)))
            .expect("live");
        assert_eq!(
            f.owner.next_deadline(),
            None,
            "the first frame rides the frame the move requests"
        );
        f.owner.tick(time_at(10));
        assert_eq!(
            frames(&f.log),
            ["I:autoscroll 10ms"],
            "the inner one scrolls; the outer one is not asked"
        );
        assert_eq!(
            f.owner.next_deadline(),
            time_at(10).checked_add(frame),
            "a scrolling frame asks for the next"
        );
        f.owner.tick(time_at(26));
        assert_eq!(frames(&f.log), ["I:autoscroll 16ms"]);
        inner_scrolls.set(false);
        f.owner.tick(time_at(42));
        assert_eq!(frames(&f.log), ["I:autoscroll 16ms", "O:autoscroll 16ms"]);
        assert_eq!(f.owner.next_deadline(), None, "nobody scrolls: frames stop");
        f.owner.tick(time_at(60));
        assert_eq!(frames(&f.log), Vec::<String>::new());
        session
            .pointer_moved(at(11.0), Some(time_at(70)))
            .expect("live");
        f.owner.tick(time_at(75));
        assert_eq!(
            frames(&f.log),
            ["I:autoscroll 5ms", "O:autoscroll 5ms"],
            "a move resumes them"
        );

        // A receiver that panics scrolls nothing: the next one out is asked, the
        // failure reaches the caller, and the next move recovers.
        let failed = Rc::new(Cell::new(false));
        let once = Rc::clone(&failed);
        *inner.on_autoscroll.borrow_mut() = Some(Box::new(move |_| {
            assert!(once.replace(true), "autoscroll failure");
            Autoscroll::Scrolling
        }));
        session
            .pointer_moved(at(12.0), Some(time_at(80)))
            .expect("live");
        let result = catch_unwind(AssertUnwindSafe(|| f.owner.tick(time_at(90))));
        assert!(result.is_err());
        assert_eq!(frames(&f.log), ["I:autoscroll 10ms", "O:autoscroll 10ms"]);
        session
            .pointer_moved(at(13.0), Some(time_at(100)))
            .expect("live");
        f.owner.tick(time_at(110));
        assert_eq!(frames(&f.log), ["I:autoscroll 10ms"]);
        assert_eq!(
            session.pointer_released(at(13.0), None),
            Ok(Some(DragOutcome::Cancelled))
        );
        assert_eq!(
            f.owner.next_deadline(),
            None,
            "a finished drag asks for no frame"
        );
    });
}

// --- the end of an OS session --------------------------------------------------------------------

/// Accepts or refuses every start, dropping the request either way.
struct ForgetfulDragSource(Result<(), DragError>);

impl PlatformDragSource for ForgetfulDragSource {
    fn start_timing(&self) -> OsDragStart {
        OsDragStart::OnLeavingWindow
    }

    fn start(&self, request: OsDragRequest) -> Result<(), DragError> {
        drop(request);
        self.0
    }
}

/// Keeps every request it refuses.
struct HoardingDragSource;

impl PlatformDragSource for HoardingDragSource {
    fn start_timing(&self) -> OsDragStart {
        OsDragStart::OnLeavingWindow
    }

    fn start(&self, request: OsDragRequest) -> Result<(), DragError> {
        STARTED.with(|started| started.borrow_mut().push(request));
        Err(NO_OS_DRAG)
    }
}

/// The OS session names the press its drag began in, so the backend starts
/// from that press and no later one; and a drag whose representations cannot
/// be offered to the OS (one claims the identity's media type, which a target
/// reading the first identity would take for another session) is refused at
/// the window's edge and stays in it. Red-check: drop the press from the
/// request, or offer the serialized representations unchecked.
/// ```diff
/// src/drag/escalation.rs
///  let request = OsDragRequest::new(
///  terms,
/// -        press,
/// +        press.filter(|_| false),
/// ```
/// ```diff
/// src/drag/escalation.rs
/// -        if seen.insert(descriptor.format.essence().to_owned()) {
/// +        if seen.insert(descriptor.format.essence().to_owned()) || true {
/// ```
fn an_os_session_names_its_press_and_offers_only_what_it_can() {
    in_lane(|f| {
        let press = IdMint::<PressId>::new().next().expect("fresh mint");
        let session = f.start_pressed(
            desktop(),
            AllowedActions::new(COPY, COPY),
            None,
            vec![DragItem::new().with_text("payload")],
            Some(press),
        );
        assert_eq!(moved(&session, 150.0), MoveOutcome::Escalating);
        let request = enter_one(f);
        assert_eq!(request.press, Some(press), "the press reaches the backend");
        let identity = request.terms.representations().last().expect("identity");
        assert!(identity.format.is_drag_identity(), "the identity is last");
    });
    in_lane(|f| {
        // Two items offer text: the OS session offers each media type once,
        // the first item's text, and serves the second item's HTML under the
        // index the terms gave it.
        let session = f.start_with(
            desktop(),
            AllowedActions::new(COPY, COPY),
            None,
            vec![
                DragItem::new().with_text("first"),
                DragItem::new()
                    .with_text("second")
                    .with_serialized(TransferFormat::Html, || {
                        Ok(TransferPayload::Html("<b>second</b>".to_owned()))
                    }),
            ],
        );
        assert_eq!(moved(&session, 150.0), MoveOutcome::Escalating);
        let mut request = enter_one(f);
        let formats: Vec<_> = request
            .terms
            .representations()
            .iter()
            .map(|descriptor| descriptor.format.essence().to_owned())
            .collect();
        assert_eq!(
            formats,
            [
                "text/plain",
                "text/html",
                flui_platform::transfer::drag::IDENTITY_ESSENCE
            ],
            "each media type once, the identity last"
        );
        assert!(
            matches!(
                (request.provider)(RepresentationIndex(0)),
                Ok(TransferPayload::Text(text)) if text == "first"
            ),
            "the first item's text"
        );
        assert!(
            matches!(
                (request.provider)(RepresentationIndex(1)),
                Ok(TransferPayload::Html(html)) if html == "<b>second</b>"
            ),
            "the second item's HTML under the second index"
        );
    });
    in_lane(|f| {
        // A press released before the host entered the session takes the
        // session with it: no backend is asked to start from whatever press
        // holds the contact by then.
        let press = IdMint::<PressId>::new().next().expect("fresh mint");
        let session = f.start_pressed(
            desktop(),
            AllowedActions::new(COPY, COPY),
            None,
            vec![DragItem::new().with_text("payload")],
            Some(press),
        );
        assert_eq!(moved(&session, 150.0), MoveOutcome::Escalating);
        session
            .pointer_released(at(150.0), None)
            .expect("a live session");
        assert!(
            f.owner.take_pending_os_drags().is_empty(),
            "nothing to enter"
        );
    });
    in_lane(|f| {
        let claimed = TransferFormat::Custom {
            mime: Mime::new(&format!(
                "{};process=1;runtime=1.1;session=1",
                flui_platform::transfer::drag::IDENTITY_ESSENCE
            )),
        };
        let session = f.start_with(
            desktop(),
            AllowedActions::new(COPY, COPY),
            None,
            vec![
                DragItem::new()
                    .with_text("payload")
                    .with_serialized(claimed, || Err(TransferError::Cancelled)),
            ],
        );
        let refused = DragError::Terms(DragRequestError::ClaimsIdentity);
        assert_eq!(moved(&session, 150.0), MoveOutcome::Refused(refused));
        assert!(
            f.owner.take_pending_os_drags().is_empty(),
            "nothing to enter"
        );
        assert_eq!(session.stage(), Ok(DragStage::InWindow));
        // A backend that starts its session as the drag starts (the web)
        // decides the terms then: the drag does not start, as for any other
        // refusal of an at-start session.
        let claimed = TransferFormat::Custom {
            mime: Mime::new(&format!(
                "{};session=2",
                flui_platform::transfer::drag::IDENTITY_ESSENCE
            )),
        };
        let at_start = window(Some(OsDragStart::AtStart));
        let start = DragStart::new(
            f.presentation,
            vec![
                DragItem::new()
                    .with_text("payload")
                    .with_serialized(claimed, || Err(TransferError::Cancelled)),
            ],
            AllowedActions::new(COPY, COPY),
        )
        .window(Rc::downgrade(&at_start))
        .hit_test(f.hit.clone());
        assert_eq!(f.handle.start(start).err(), Some(refused));
        assert!(f.owner.take_pending_os_drags().is_empty());
    });
}

/// A session that left its window and waits for the host to enter its OS session.
fn escalated(f: &Fixture) -> DragSession {
    let session = f.start_with(
        desktop(),
        AllowedActions::new(COPY, COPY),
        None,
        vec![DragItem::new().with_text("payload")],
    );
    assert_eq!(moved(&session, 150.0), MoveOutcome::Escalating);
    session
}

fn the_one_pending(f: &Fixture) -> PendingOsDrag {
    let mut pending = f.owner.take_pending_os_drags();
    assert_eq!(pending.len(), 1, "one OS session");
    pending.remove(0)
}

const ENDED_CANCELLED: &str = "observer:ended Cancelled";

/// A session the OS took ends however its backend lets go of the end hook:
/// called, dropped uncalled while the OS runs it or inside a start that
/// succeeded, or never started at all. A hook dropped inside a start that
/// failed is the refusal's, and one a refusing backend kept means nothing.
fn an_os_session_ends_however_its_end_hook_goes() {
    in_lane(|f| {
        let session = escalated(f);
        let request = enter_os(the_one_pending(f));
        assert_eq!(session.stage(), Ok(DragStage::System));
        drop(request);
        assert_eq!(
            session.outcome(),
            Some(DragOutcome::Cancelled),
            "dropped uncalled"
        );
        assert_eq!(count(&f.log, ENDED_CANCELLED), 1);
    });
    in_lane(|f| {
        let session = escalated(f);
        assert_eq!(
            the_one_pending(f).start(Some(&ForgetfulDragSource(Ok(())))),
            Ok(())
        );
        assert_eq!(
            session.outcome(),
            Some(DragOutcome::Cancelled),
            "dropped inside a start that succeeded"
        );
        assert_eq!(count(&f.log, ENDED_CANCELLED), 1);
    });
    in_lane(|f| {
        let session = escalated(f);
        drop(the_one_pending(f));
        assert_eq!(
            session.outcome(),
            Some(DragOutcome::Cancelled),
            "never started"
        );
        assert_eq!(count(&f.log, ENDED_CANCELLED), 1);
    });
    in_lane(|f| {
        let session = escalated(f);
        let pending = the_one_pending(f);
        let key = pending.key();
        assert_eq!(
            pending.start(Some(&ForgetfulDragSource(Err(NO_OS_DRAG)))),
            Err(NO_OS_DRAG)
        );
        assert_eq!(
            session.stage(),
            Ok(DragStage::System),
            "a refusal, not an end"
        );
        f.owner.os_drag_refused(key, NO_OS_DRAG);
        assert_eq!(session.stage(), Ok(DragStage::InWindow));
        assert_eq!(count(&f.log, ENDED_CANCELLED), 0);
    });
    in_lane(|f| {
        let session = escalated(f);
        let pending = the_one_pending(f);
        let key = pending.key();
        assert_eq!(pending.start(Some(&HoardingDragSource)), Err(NO_OS_DRAG));
        f.owner.os_drag_refused(key, NO_OS_DRAG);
        let kept = take_started().pop().expect("kept");
        (kept.on_end)(OsDragEnd::Dropped(COPY));
        assert_eq!(
            session.stage(),
            Ok(DragStage::InWindow),
            "the refused session's old hook ends nothing"
        );
        assert!(
            !logged(&f.log)
                .iter()
                .any(|line| line.starts_with("observer:ended")),
            "{:?}",
            logged(&f.log)
        );
    });
}

/// A value whose destructor fails.
struct PanicsOnDrop;

impl Drop for PanicsOnDrop {
    fn drop(&mut self) {
        panic!("value dropped");
    }
}

/// The OS ends a session whose handle is gone: the entry goes with it, and the
/// drag's value failing as it is dropped does not keep the observer from
/// hearing the end.
fn an_os_end_whose_value_fails_to_drop_still_tells_the_observer() {
    in_lane(|f| {
        let session = f.start_with(
            desktop(),
            AllowedActions::new(COPY, COPY),
            None,
            vec![
                DragItem::new()
                    .with_text("payload")
                    .with_value(PanicsOnDrop),
            ],
        );
        assert_eq!(moved(&session, 150.0), MoveOutcome::Escalating);
        let OsDragParts {
            provider, on_end, ..
        } = enter_os(the_one_pending(f));
        drop(provider);
        drop(session);
        let failure = catch_unwind(AssertUnwindSafe(|| on_end(OsDragEnd::Dropped(COPY))))
            .expect_err("the value's failure propagates");
        assert_eq!(
            flui_foundation::panic::payload_text(failure.as_ref()),
            Some("value dropped")
        );
        assert_eq!(
            count(
                &f.log,
                "observer:ended Dropped { action: TransferActions(COPY) }"
            ),
            1,
            "{:?}",
            logged(&f.log)
        );
    });
}

/// A receiver fails with an OS drop, and so does telling the OS the target is
/// done: the receiver's failure is the one that propagates.
fn a_drop_whose_receiver_and_conclusion_fail_reports_the_receiver() {
    in_lane(|f| {
        let spot = f.spot("D", 0.0, 100.0, Some(COPY));
        *spot.on_drop.borrow_mut() = Some(Box::new(|| panic!("drop failure")));
        f.source
            .fail_conclude
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let offer = f.text_offer();
        let id = offer.id();
        f.deliver(
            f.presentation,
            DragDropEvent::Entered {
                offer,
                allowed: COPY,
                position: Some(Point::new(5.0, 5.0)),
            },
        );
        let failure = catch_unwind(AssertUnwindSafe(|| {
            f.deliver(
                f.presentation,
                DragDropEvent::Dropped {
                    id,
                    action: COPY,
                    position: None,
                },
            );
        }))
        .expect_err("the drop fails");
        assert_eq!(
            flui_foundation::panic::payload_text(failure.as_ref()),
            Some("drop failure")
        );
        assert_eq!(
            *f.source.concluded.borrow_mut(),
            [id],
            "the OS was still told"
        );
    });
}

/// One OS offer over two windows of the runtime is two hovers: closing one
/// window leaves its receivers, and the other window's hover takes the drop.
fn one_offer_over_two_windows_is_two_hovers() {
    in_lane(|f| {
        let second = presentation(2);
        f.owner.attach_presentation(
            second,
            WindowId::try_from_raw(2).expect("a nonzero window id"),
            f.hit.clone(),
        );
        let _first_spot = f.spot("A", 0.0, 50.0, Some(COPY));
        let _second_spot = f.spot("B", 50.0, 100.0, Some(COPY));
        let offer = f.text_offer();
        let id = offer.id();
        for (over, x) in [(f.presentation, 5.0), (second, 80.0)] {
            f.deliver(
                over,
                DragDropEvent::Entered {
                    offer: offer.clone(),
                    allowed: COPY,
                    position: Some(Point::new(x, 5.0)),
                },
            );
        }
        f.owner.detach_presentation(second);
        assert_eq!(
            logged(&f.log),
            ["A:enter", "B:enter", "B:left"],
            "the closing window's hover left, the other's stays"
        );
        f.deliver(
            f.presentation,
            DragDropEvent::Dropped {
                id,
                action: COPY,
                position: None,
            },
        );
        assert_eq!(count(&f.log, "A:dropped COPY"), 1, "{:?}", logged(&f.log));
    });
}

/// A receiver over one window fetches from an OS offer, and the offer drops
/// over another window: the OS is not told the target is done until that
/// fetch resolves.
fn a_drop_waits_for_a_fetch_made_over_another_window() {
    in_lane(|f| {
        let (id, fetch) = dropped_while_fetching_elsewhere(f);
        drop(fetch);
        f.owner.tick(time_at(0));
        assert_eq!(*f.source.concluded.borrow_mut(), [id]);
        assert_eq!(
            count(&f.log, "B:left"),
            1,
            "the other window's hover leaves with the offer"
        );
    });
}

/// The window the drop landed in closes while a fetch made over another
/// window is outstanding: the OS is still not told until that fetch resolves.
fn closing_the_dropped_window_waits_for_a_fetch_made_over_another() {
    in_lane(|f| {
        let (id, fetch) = dropped_while_fetching_elsewhere(f);
        f.owner.detach_presentation(f.presentation);
        assert!(
            f.source.concluded.borrow_mut().is_empty(),
            "the fetch over the other window is outstanding"
        );
        drop(fetch);
        f.owner.tick(time_at(0));
        assert_eq!(*f.source.concluded.borrow_mut(), [id]);
    });
}

/// The same offer hovers two windows, each over an accepting receiver, and the
/// pointer is over the first: the second window's receiver going away does not
/// withdraw the first window's answer.
fn another_windows_hover_keeps_the_answer_standing() {
    in_lane(|f| {
        let second = presentation(2);
        f.owner.attach_presentation(
            second,
            WindowId::try_from_raw(2).expect("a nonzero window id"),
            f.hit.clone(),
        );
        let _first_spot = f.spot("A", 0.0, 50.0, Some(COPY));
        let leaving = f.unregistered("B", Some(COPY), None);
        let ticket = f.register(&leaving, 50.0, 100.0);
        let offer = f.text_offer();
        let id = offer.id();
        for (over, x) in [(second, 80.0), (f.presentation, 5.0)] {
            f.deliver(
                over,
                DragDropEvent::Entered {
                    offer: offer.clone(),
                    allowed: COPY,
                    position: Some(Point::new(x, 5.0)),
                },
            );
        }
        f.dispatch
            .unregister_local_payload(ticket)
            .expect("registered");
        f.owner.tick(time_at(0));
        assert_eq!(count(&f.log, "B:left"), 1, "{:?}", logged(&f.log));
        assert_eq!(
            f.source.feedback.borrow_mut().last(),
            Some(&(id, DropFeedback { accept: Some(COPY) })),
            "the window under the pointer still accepts"
        );
    });
}

/// A receiver fetches from an OS offer over one window, and the pointer moves
/// on: that window hears the offer exit, and the drop lands over another. The
/// OS is not told the target is done until the fetch resolves.
fn a_fetch_from_a_hover_that_left_holds_the_drop_open() {
    in_lane(|f| {
        let (offer, fetch) = fetched_over_a_window_that_left(f, true);
        let id = offer.id();
        f.deliver(
            f.presentation,
            DragDropEvent::Dropped {
                id,
                action: COPY,
                position: None,
            },
        );
        assert!(
            f.source.concluded.borrow_mut().is_empty(),
            "the fetch made over the window the pointer left is outstanding"
        );
        drop(fetch);
        f.owner.tick(time_at(0));
        assert_eq!(*f.source.concluded.borrow_mut(), [id]);
    });
}

/// The only hover of an offer leaves while a fetch it made is in flight, and
/// the offer comes back over another window and drops: the earlier fetch
/// still holds the drop open.
fn an_offer_outlives_its_last_hover_while_a_fetch_is_in_flight() {
    in_lane(|f| {
        let (offer, fetch) = fetched_over_a_window_that_left(f, false);
        let id = offer.id();
        f.deliver(
            f.presentation,
            DragDropEvent::Entered {
                offer,
                allowed: COPY,
                position: Some(Point::new(5.0, 5.0)),
            },
        );
        f.deliver(
            f.presentation,
            DragDropEvent::Dropped {
                id,
                action: COPY,
                position: None,
            },
        );
        assert!(
            f.source.concluded.borrow_mut().is_empty(),
            "the fetch made before the offer left is outstanding"
        );
        drop(fetch);
        f.owner.tick(time_at(0));
        assert_eq!(*f.source.concluded.borrow_mut(), [id]);
    });
}

/// An offer enters a second window, whose receiver fetches from it, and then
/// exits that window; with `stay`, the offer is still over the first window
/// meanwhile, otherwise the second window was its only hover.
fn fetched_over_a_window_that_left(f: &Fixture, stay: bool) -> (DataTransferOffer, DragFetch) {
    let second = presentation(2);
    f.owner.attach_presentation(
        second,
        WindowId::try_from_raw(2).expect("a nonzero window id"),
        f.hit.clone(),
    );
    let _first_spot = f.spot("A", 0.0, 50.0, Some(COPY));
    let fetcher = Rc::new(Spot {
        name: "B",
        log: Rc::clone(&f.log),
        answer: Cell::new(Some(COPY)),
        on_enter: RefCell::new(None),
        on_leave: RefCell::new(None),
        spring: None,
        scopes: RefCell::default(),
        values: RefCell::default(),
        fetch_text: true,
        fetched: RefCell::default(),
        on_spring: RefCell::new(None),
        on_autoscroll: RefCell::new(None),
        on_drop: RefCell::new(None),
    });
    f.register(&fetcher, 50.0, 100.0);
    let offer = f.text_offer();
    let id = offer.id();
    let mut over = vec![(second, 80.0)];
    if stay {
        over.push((f.presentation, 5.0));
    }
    for (window, x) in over {
        f.deliver(
            window,
            DragDropEvent::Entered {
                offer: offer.clone(),
                allowed: COPY,
                position: Some(Point::new(x, 5.0)),
            },
        );
    }
    let fetch = fetcher.fetched.borrow_mut().pop().expect("B fetched");
    f.deliver(second, DragDropEvent::Exited { id });
    assert_eq!(count(&f.log, "B:left"), 1);
    (offer, fetch)
}

/// The last fetch of a dropped offer ends on another thread while the owner's
/// loop sleeps: releasing it wakes the owner, which then has the drop to
/// conclude. Without the wake nothing would tick the owner until unrelated
/// input arrived, and the OS would wait on the target all that time.
fn the_last_fetch_resolved_off_thread_wakes_the_owner() {
    in_lane(|f| {
        let (id, fetch) = dropped_while_fetching_elsewhere(f);
        let (_, index, completer) = f
            .source
            .requests
            .borrow_mut()
            .pop()
            .expect("the receiver's request reached the source");
        assert_eq!(index, RepresentationIndex(0));
        assert_eq!(
            f.wakes.load(Ordering::SeqCst),
            0,
            "the fetch is outstanding"
        );
        assert_eq!(f.owner.next_deadline(), None, "nothing to conclude yet");

        completer.complete(Ok(TransferPayload::Text("hello".into())));
        std::thread::spawn(move || {
            let mut fetch = std::pin::pin!(fetch);
            let mut context = std::task::Context::from_waker(std::task::Waker::noop());
            assert!(matches!(
                fetch.as_mut().poll(&mut context),
                std::task::Poll::Ready(Ok(_))
            ));
        })
        .join()
        .expect("the fetch resolves off the owner's thread");

        assert_eq!(
            f.wakes.load(Ordering::SeqCst),
            1,
            "the owner is woken when the last request of the drop resolves"
        );
        assert_eq!(f.owner.next_deadline(), Some(EventTime::from_nanos(0)));
        f.owner.tick(time_at(0));
        assert_eq!(*f.source.concluded.borrow_mut(), [id]);
    });
}

/// A fetch dropped on another thread before it resolves releases the drop the
/// same way.
fn the_last_fetch_dropped_off_thread_wakes_the_owner() {
    in_lane(|f| {
        let (id, fetch) = dropped_while_fetching_elsewhere(f);
        std::thread::spawn(move || drop(fetch))
            .join()
            .expect("the fetch is dropped off the owner's thread");

        assert_eq!(f.wakes.load(Ordering::SeqCst), 1);
        f.owner.tick(time_at(0));
        assert_eq!(*f.source.concluded.borrow_mut(), [id]);
    });
}

/// An offer over two windows, a receiver over the second fetching from it,
/// dropped over the first, on `A`, which looks for a value the offer lacks: the
/// drop and the outstanding fetch.
fn dropped_while_fetching_elsewhere(f: &Fixture) -> (DataTransferId, DragFetch) {
    f.spot("A", 0.0, 50.0, Some(COPY));
    dropped_on_a_target_while_fetching_elsewhere(f)
}

/// [`dropped_while_fetching_elsewhere`] on the target `f` has over the left
/// half of the first window.
fn dropped_on_a_target_while_fetching_elsewhere(f: &Fixture) -> (DataTransferId, DragFetch) {
    let second = presentation(2);
    f.owner.attach_presentation(
        second,
        WindowId::try_from_raw(2).expect("a nonzero window id"),
        f.hit.clone(),
    );
    let fetcher = Rc::new(Spot {
        name: "B",
        log: Rc::clone(&f.log),
        answer: Cell::new(Some(COPY)),
        on_enter: RefCell::new(None),
        on_leave: RefCell::new(None),
        spring: None,
        scopes: RefCell::default(),
        values: RefCell::default(),
        fetch_text: true,
        fetched: RefCell::default(),
        on_spring: RefCell::new(None),
        on_autoscroll: RefCell::new(None),
        on_drop: RefCell::new(None),
    });
    f.register(&fetcher, 50.0, 100.0);
    let offer = f.text_offer();
    let id = offer.id();
    for (over, x) in [(second, 80.0), (f.presentation, 5.0)] {
        f.deliver(
            over,
            DragDropEvent::Entered {
                offer: offer.clone(),
                allowed: COPY,
                position: Some(Point::new(x, 5.0)),
            },
        );
    }
    let fetch = fetcher.fetched.borrow_mut().pop().expect("B fetched");
    f.deliver(
        f.presentation,
        DragDropEvent::Dropped {
            id,
            action: COPY,
            position: None,
        },
    );
    assert!(
        f.source.concluded.borrow_mut().is_empty(),
        "the fetch over the other window is outstanding"
    );
    (id, fetch)
}

/// A receiver drawn through a perspective tilt.
struct TiltedPlane {
    seen: RefCell<Vec<Offset<f64>>>,
}

impl DropReceiver for TiltedPlane {
    fn drag_entered(&self, _: &DragView<'_>, at: DragPoint) -> DropFeedback {
        self.seen.borrow_mut().push(at.local);
        DropFeedback { accept: Some(COPY) }
    }
    fn drag_moved(&self, _: &DragView<'_>, at: DragPoint) -> DropFeedback {
        self.seen.borrow_mut().push(at.local);
        DropFeedback { accept: Some(COPY) }
    }
    fn drag_left(&self, _: &DragView<'_>) {}
    fn dropped(&self, _: &DragView<'_>, _: DragPoint, _: TransferActions) {}
}

/// Puts one receiver under a perspective tilt over the whole window.
struct TiltProbe {
    forward: flui_foundation::geometry::Matrix4,
    target: LocalPayloadTarget,
}

impl HitTestProbe for TiltProbe {
    fn probe(
        &self,
        _: Offset<f64>,
        _: PointerKind,
        result: &mut HitTestResult,
    ) -> Result<(), InteractionDispatchError> {
        result
            .with_paint_transform(self.forward, |result| {
                result.add(
                    HitTestEntry::new(RenderId::new(1))
                        .metadata(HitMetadata::new(self.target.clone())),
                );
            })
            .expect("an invertible tilt");
        Ok(())
    }
}

/// A receiver under a perspective ancestor sees the drag at the point of its
/// own plane under the pointer, as a pointer target under it would.
fn a_receiver_under_perspective_sees_its_own_plane() {
    use flui_foundation::geometry::Matrix4;
    in_lane(|f| {
        // Perspective with depth, over a tilt toward the viewer.
        let mut perspective = Matrix4::identity();
        perspective[(3, 2)] = -0.002;
        let forward = perspective * Matrix4::rotation_x(0.6);
        let plane = Rc::new(TiltedPlane {
            seen: RefCell::new(Vec::new()),
        });
        let target = f
            .dispatch
            .register_local_payload(Rc::new(DropReceiverSlot(plane.clone())))
            .expect("active lane");
        let hit = HitTestHandle::new(f.dispatch.clone(), Rc::new(TiltProbe { forward, target }));
        let window = desktop();
        let session = f
            .handle
            .start(
                DragStart::new(
                    f.presentation,
                    vec![DragItem::new().with_value("payload".to_owned())],
                    AllowedActions::within(COPY),
                )
                .pointer(PointerSource::new(
                    PointerId::try_from(1_u64).expect("pointer"),
                    PointerKind::Touch,
                ))
                .window(Rc::downgrade(&window))
                .hit_test(hit),
            )
            .expect("a valid drag starts");
        // Where the plane's own point (20, 30) appears on screen.
        let (x, y) = forward
            .project_plane_point(20.0, 30.0)
            .expect("the point is in front of the camera");
        session
            .pointer_moved(Offset::new(x, y), None)
            .expect("a live session");
        let seen = plane.seen.borrow();
        let local = seen.first().expect("the receiver is under the drag");
        assert!(
            (local.dx - 20.0).abs() < 1e-6 && (local.dy - 30.0).abs() < 1e-6,
            "the receiver's own point, not a projection of the screen point: {local:?}"
        );
        drop(seen);
        session.cancel().expect("a live session");
    });
}

// --- a fetch is held to the limit the target asked for ------------------------------------------

/// A receiver that asks for the drag's text under `limits` on entry and keeps
/// the request.
struct LimitedFetch {
    limits: TransferLimits,
    fetched: RefCell<Vec<DragFetch>>,
}

impl LimitedFetch {
    fn register(f: &Fixture, max_bytes: u64) -> Rc<Self> {
        let receiver = Rc::new(Self {
            limits: TransferLimits::default().with_max_bytes(max_bytes),
            fetched: RefCell::default(),
        });
        let target = f
            .dispatch
            .register_local_payload(Rc::new(DropReceiverSlot(receiver.clone())))
            .expect("active lane");
        f.probe.spots.borrow_mut().push((0.0, 100.0, target));
        receiver
    }

    fn resolved(&self) -> Result<TransferPayload, TransferError> {
        let fetch = self.fetched.borrow_mut().pop().expect("a request was made");
        let mut fetch = std::pin::pin!(fetch);
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        let std::task::Poll::Ready(result) = fetch.as_mut().poll(&mut context) else {
            panic!("the fetch has its answer");
        };
        result
    }
}

impl DropReceiver for LimitedFetch {
    fn drag_entered(&self, drag: &DragView<'_>, _: DragPoint) -> DropFeedback {
        if let Some(fetch) = drag.request(&TransferFormat::Text, self.limits) {
            self.fetched.borrow_mut().push(fetch);
        }
        DropFeedback { accept: Some(COPY) }
    }
    fn drag_moved(&self, _: &DragView<'_>, _: DragPoint) -> DropFeedback {
        DropFeedback { accept: Some(COPY) }
    }
    fn drag_left(&self, _: &DragView<'_>) {}
    fn dropped(&self, _: &DragView<'_>, _: DragPoint, _: TransferActions) {}
}

/// A drag in its own window: the items serialize the text in process.
fn fetched_in_process(max_bytes: u64) -> Result<TransferPayload, TransferError> {
    let mut result = None;
    in_lane(|f| {
        let receiver = LimitedFetch::register(f, max_bytes);
        let session = f.start_with(
            desktop(),
            AllowedActions::within(COPY),
            None,
            vec![DragItem::new().with_text("hello")],
        );
        assert_eq!(moved(&session, 10.0), MoveOutcome::Tracking(Some(COPY)));
        result = Some(receiver.resolved());
    });
    result.expect("the lane ran")
}

/// Another application's drag: the OS side answers with the text whatever the
/// limit was, as a backend that forgot to hold it would.
fn fetched_from_the_os(max_bytes: u64) -> Result<TransferPayload, TransferError> {
    let mut result = None;
    in_lane(|f| {
        let receiver = LimitedFetch::register(f, max_bytes);
        f.deliver(
            f.presentation,
            DragDropEvent::Entered {
                offer: f.text_offer(),
                allowed: COPY,
                position: Some(Point::new(5.0, 5.0)),
            },
        );
        let (_, _, completer) = f
            .source
            .requests
            .borrow_mut()
            .pop()
            .expect("the request reached the OS side");
        completer.complete(Ok(TransferPayload::Text("hello".into())));
        result = Some(receiver.resolved());
    });
    result.expect("the lane ran")
}

/// One way a target fetches the drag's text under a byte limit.
type FetchPath = fn(u64) -> Result<TransferPayload, TransferError>;

/// The limit holds on every path a fetch takes, refused with the size and the
/// limit; a payload of exactly the limit is delivered.
fn a_fetch_is_held_to_its_limit_on_every_path() {
    let paths: [(&str, FetchPath); 2] = [
        ("in process", fetched_in_process),
        ("from the OS", fetched_from_the_os),
    ];
    for (path, fetch) in paths {
        let over = fetch(4);
        assert!(
            matches!(
                over,
                Err(TransferError::TooLarge {
                    actual: 5,
                    limit: 4
                })
            ),
            "{path}: one byte past the limit is refused: {over:?}"
        );
        let at = fetch(5);
        assert!(
            matches!(&at, Ok(TransferPayload::Text(text)) if text == "hello"),
            "{path}: exactly the limit is delivered: {at:?}"
        );
    }
}

#[test]
fn drag_sessions() {
    run_table(
        "drag sessions",
        &[
            (
                "an_os_session_names_its_press_and_offers_only_what_it_can",
                an_os_session_names_its_press_and_offers_only_what_it_can,
            ),
            (
                "a_fetch_is_held_to_its_limit_on_every_path",
                a_fetch_is_held_to_its_limit_on_every_path,
            ),
            (
                "a_receiver_under_perspective_sees_its_own_plane",
                a_receiver_under_perspective_sees_its_own_plane,
            ),
            (
                "a_drop_waits_for_a_fetch_made_over_another_window",
                a_drop_waits_for_a_fetch_made_over_another_window,
            ),
            (
                "the_last_fetch_resolved_off_thread_wakes_the_owner",
                the_last_fetch_resolved_off_thread_wakes_the_owner,
            ),
            (
                "the_last_fetch_dropped_off_thread_wakes_the_owner",
                the_last_fetch_dropped_off_thread_wakes_the_owner,
            ),
            (
                "a_fetch_from_a_hover_that_left_holds_the_drop_open",
                a_fetch_from_a_hover_that_left_holds_the_drop_open,
            ),
            (
                "an_offer_outlives_its_last_hover_while_a_fetch_is_in_flight",
                an_offer_outlives_its_last_hover_while_a_fetch_is_in_flight,
            ),
            (
                "closing_the_dropped_window_waits_for_a_fetch_made_over_another",
                closing_the_dropped_window_waits_for_a_fetch_made_over_another,
            ),
            (
                "another_windows_hover_keeps_the_answer_standing",
                another_windows_hover_keeps_the_answer_standing,
            ),
            (
                "an_os_session_ends_however_its_end_hook_goes",
                an_os_session_ends_however_its_end_hook_goes,
            ),
            (
                "an_os_end_whose_value_fails_to_drop_still_tells_the_observer",
                an_os_end_whose_value_fails_to_drop_still_tells_the_observer,
            ),
            (
                "a_drop_whose_receiver_and_conclusion_fail_reports_the_receiver",
                a_drop_whose_receiver_and_conclusion_fail_reports_the_receiver,
            ),
            (
                "one_offer_over_two_windows_is_two_hovers",
                one_offer_over_two_windows_is_two_hovers,
            ),
            (
                "an_undated_hover_still_comes_due",
                an_undated_hover_still_comes_due,
            ),
            (
                "a_held_hover_spring_loads_only_once_released",
                a_held_hover_spring_loads_only_once_released,
            ),
            (
                "a_receiver_removed_mid_hover_leaves_once_and_takes_no_drop",
                a_receiver_removed_mid_hover_leaves_once_and_takes_no_drop,
            ),
            (
                "a_withdrawal_that_fails_still_withdraws_the_other_answers",
                a_withdrawal_that_fails_still_withdraws_the_other_answers,
            ),
            (
                "a_withdrawal_that_fails_in_a_tick_is_told_again",
                a_withdrawal_that_fails_in_a_tick_is_told_again,
            ),
            (
                "a_move_the_os_never_heard_keeps_the_withdrawal_owed",
                a_move_the_os_never_heard_keeps_the_withdrawal_owed,
            ),
            (
                "a_replaced_registration_is_a_new_receiver",
                a_replaced_registration_is_a_new_receiver,
            ),
            (
                "two_sessions_competing_for_one_target",
                two_sessions_competing_for_one_target,
            ),
            (
                "a_receiver_panicking_in_spring_loading_is_contained",
                a_receiver_panicking_in_spring_loading_is_contained,
            ),
            (
                "a_repeated_offer_keeps_one_hover_and_concurrent_offers_stay_apart",
                a_repeated_offer_keeps_one_hover_and_concurrent_offers_stay_apart,
            ),
            (
                "autoscroll_frames_ask_innermost_first_until_one_scrolls",
                autoscroll_frames_ask_innermost_first_until_one_scrolls,
            ),
            (
                "in_window_drag_keeps_second_finger_and_pen",
                in_window_drag_keeps_second_finger_and_pen,
            ),
            (
                "escalates_only_outside_window_with_outside_actions_or_sibling_presentation",
                escalates_only_outside_window_with_outside_actions_or_sibling_presentation,
            ),
            (
                "an_at_start_backend_decides_at_the_start_and_never_escalates_later",
                an_at_start_backend_decides_at_the_start_and_never_escalates_later,
            ),
            (
                "a_refused_os_drag_still_drops_in_its_window",
                a_refused_os_drag_still_drops_in_its_window,
            ),
            (
                "drag_between_presentations_of_one_runtime_redeems_the_value",
                drag_between_presentations_of_one_runtime_redeems_the_value,
            ),
            (
                "drop_reaches_only_last_accepting_target",
                drop_reaches_only_last_accepting_target,
            ),
            (
                "a_receiver_that_accepted_and_then_declined_gets_no_drop",
                a_receiver_that_accepted_and_then_declined_gets_no_drop,
            ),
            (
                "declined_target_under_pointer_receives_leave",
                declined_target_under_pointer_receives_leave,
            ),
            (
                "concurrent_sessions_are_independent",
                concurrent_sessions_are_independent,
            ),
            (
                "session_id_exhaustion_refuses_permanently",
                session_id_exhaustion_refuses_permanently,
            ),
            (
                "value_is_redeemed_only_in_source_runtime",
                value_is_redeemed_only_in_source_runtime,
            ),
            ("refusals_at_start", refusals_at_start),
            (
                "a_drop_is_concluded_once_its_requests_resolve",
                a_drop_is_concluded_once_its_requests_resolve,
            ),
            (
                "a_drop_is_taken_with_all_its_target_asked_for",
                a_drop_is_taken_with_all_its_target_asked_for,
            ),
            (
                "a_receiver_that_cancels_the_session_while_entered_still_leaves_once",
                a_receiver_that_cancels_the_session_while_entered_still_leaves_once,
            ),
            (
                "a_cancel_whose_observer_panics_keeps_the_first_failure",
                a_cancel_whose_observer_panics_keeps_the_first_failure,
            ),
            (
                "a_drag_of_the_runtime_ends_as_its_target_took_the_data",
                a_drag_of_the_runtime_ends_as_its_target_took_the_data,
            ),
            (
                "a_drop_is_judged_by_the_receiver_that_took_it",
                a_drop_is_judged_by_the_receiver_that_took_it,
            ),
            (
                "a_receiver_is_told_apart_from_the_one_it_replaced",
                a_receiver_is_told_apart_from_the_one_it_replaced,
            ),
            (
                "a_runtime_that_stops_tells_how_its_drops_stand",
                a_runtime_that_stops_tells_how_its_drops_stand,
            ),
            (
                "a_drop_whose_hover_is_gone_fails",
                a_drop_whose_hover_is_gone_fails,
            ),
            (
                "a_paste_whose_receiver_panics_ends_the_held_cut",
                a_paste_whose_receiver_panics_ends_the_held_cut,
            ),
            (
                "closing_the_window_that_took_a_drop_waits_for_its_fetch",
                closing_the_window_that_took_a_drop_waits_for_its_fetch,
            ),
            (
                "a_panicking_hover_before_an_os_drop_still_concludes_it",
                a_panicking_hover_before_an_os_drop_still_concludes_it,
            ),
            (
                "a_panicking_receiver_does_not_strand_the_others",
                a_panicking_receiver_does_not_strand_the_others,
            ),
            (
                "spring_loading_hook_fires_once_per_hover",
                spring_loading_hook_fires_once_per_hover,
            ),
            (
                "resting_os_drop_delivers_to_hovered_receiver_and_recheck_updates_feedback",
                resting_os_drop_delivers_to_hovered_receiver_and_recheck_updates_feedback,
            ),
        ],
    );
}

/// Resting-pointer OS drop race (ADR-0211 §16):
/// 1. When the pointer rests at the same point, `Dropped` delivers to the
///    receiver that answered the OS without re-hit-testing a shifted tree.
/// 2. `recheck_resting_offers` re-hit-tests when the tree shifts under a
///    resting OS drag and pushes updated `DropFeedback` to the OS.
fn resting_os_drop_delivers_to_hovered_receiver_and_recheck_updates_feedback() {
    let lane = InteractionLane::try_new().expect("lane");
    lane.enter(|| {
        let f = Fixture::new(&lane);
        let first = f.unregistered("A", Some(COPY), None);
        let second = f.unregistered("B", Some(MOVE), None);
        f.register(&first, 0.0, 100.0);

        let offer = f.text_offer();
        let id = offer.id();
        let here = Point::new(10.0, 10.0);

        // Hover over A at `here`: OS caches COPY.
        f.deliver(
            f.presentation,
            DragDropEvent::Entered {
                offer,
                allowed: COPY | MOVE,
                position: Some(here),
            },
        );
        assert_eq!(
            f.source.feedback.borrow().last().map(|(_, fb)| fb.accept),
            Some(Some(COPY))
        );

        // Shift the tree under the resting pointer (replace A's spot with B)
        // WITHOUT calling recheck_resting_offers yet, then drop at `here`.
        // A is still registered, so the drop must go to A (whom the OS asked),
        // never to B (whom the OS never asked).
        f.probe.spots.borrow_mut().clear();
        f.register(&second, 0.0, 100.0);
        f.deliver(
            f.presentation,
            DragDropEvent::Dropped {
                id,
                action: COPY,
                position: Some(here),
            },
        );
        let log = logged(&f.log);
        assert!(
            log.contains(&"A:dropped COPY".to_owned()),
            "resting drop must deliver to the receiver that answered the OS: {log:?}"
        );
        assert!(
            !log.iter().any(|line| line.starts_with("B:")),
            "resting drop must not re-hit-test into an unasked receiver: {log:?}"
        );

        // Now verify `recheck_resting_offers` updates DropFeedback when the
        // tree shifts under a resting OS drag on a committed frame.
        let offer2 = f.text_offer();
        let id2 = offer2.id();
        f.probe.spots.borrow_mut().clear();
        f.register(&first, 0.0, 100.0);
        f.deliver(
            f.presentation,
            DragDropEvent::Entered {
                offer: offer2,
                allowed: COPY | MOVE,
                position: Some(here),
            },
        );
        assert_eq!(
            f.source.feedback.borrow().last().map(|(_, fb)| fb.accept),
            Some(Some(COPY))
        );

        // No tree change -> recheck returns false and does not spam drag_moved.
        let changed_same = f
            .owner
            .recheck_resting_offers(f.presentation, &mut |pos, kind| {
                f.hit.hit_test_at(pos, kind).ok().map(|s| s.path().to_vec())
            });
        assert!(!changed_same, "unchanged tree must not re-run drag_moved");

        // Tree shifts to B -> recheck returns true and updates OS feedback to MOVE.
        f.probe.spots.borrow_mut().clear();
        f.register(&second, 0.0, 100.0);
        let changed = f
            .owner
            .recheck_resting_offers(f.presentation, &mut |pos, kind| {
                f.hit.hit_test_at(pos, kind).ok().map(|s| s.path().to_vec())
            });
        assert!(changed, "shifted tree must update resting OS offer");
        assert_eq!(
            f.source.feedback.borrow().last().map(|(_, fb)| fb.accept),
            Some(Some(MOVE))
        );

        // Dropping with MOVE now delivers to B.
        f.deliver(
            f.presentation,
            DragDropEvent::Dropped {
                id: id2,
                action: MOVE,
                position: Some(here),
            },
        );
        assert!(logged(&f.log).contains(&"B:dropped MOVE".to_owned()));
    });
}

/// An OS drag that the backend refuses once its source let go of the session has nobody to go on
/// in the window for: it ends.
///
/// Red-check: bring it back to its window, and its source never hears the end.
/// ```diff
/// src/drag/owner.rs
/// -            let unheld = entry.released.then_some(slot);
/// +            let unheld = entry.released.then_some(slot).filter(|_| false);
/// ```
#[test]
fn a_refusal_of_a_released_session_ends_it() {
    in_lane(|f| {
        let session = escalated(f);
        let pending = the_one_pending(f);
        let key = pending.key();
        drop(session);
        f.owner.os_drag_refused(key, NO_OS_DRAG);
        assert_eq!(count(&f.log, ENDED_CANCELLED), 1, "{:?}", logged(&f.log));
    });
}

/// A receiver that moves the drag from its own leave does not have the next one moved before it is
/// entered, or entered twice.
///
/// Red-check: go on with the move that the newer one overtook, and the receiver is entered twice.
/// ```diff
/// src/drag/tracker.rs
///  for step in &hits_plan {
///  let call = {
///  let mut state = self.state.borrow_mut();
/// -                if state.ended || state.moves != this_move {
/// +                if state.ended {
/// @@
/// -                    .find(|entered| entered.is(&step.key, &step.receiver))
/// +                    .find(|_| false)
/// ```
#[test]
fn a_reentrant_move_from_a_leave_does_not_move_before_the_enter() {
    in_lane(|f| {
        let a = f.spot("A", 0.0, 50.0, Some(COPY));
        let _b = f.spot("B", 50.0, 100.0, Some(COPY));
        let session = Rc::new(f.start(desktop(), AllowedActions::within(COPY)));
        let again = Rc::clone(&session);
        *a.on_leave.borrow_mut() = Some(Box::new(move || {
            let _ = again.pointer_moved(at(60.0), None);
        }));
        moved(&session, 10.0);
        moved(&session, 60.0);
        let log = logged(&f.log);
        let first_of_b = log.iter().find(|line| line.starts_with("B:"));
        assert_eq!(first_of_b.map(String::as_str), Some("B:enter"), "{log:?}");
        assert_eq!(count(&f.log, "B:enter"), 1, "{log:?}");
        assert_eq!(
            session.pointer_released(at(60.0), None),
            Ok(Some(DragOutcome::Dropped { action: COPY })),
            "the newer move's answer stands"
        );
    });
}

/// A receiver the drag left while a move was being delivered hears nothing more of that move.
///
/// Red-check: deliver the rest of a move a callback overtook, and the receiver is entered after its
/// leave.
/// ```diff
/// src/drag/tracker.rs
///  for step in &hits_plan {
///  let call = {
///  let mut state = self.state.borrow_mut();
/// -                if state.ended || state.moves != this_move {
/// +                if state.ended {
/// ```
#[test]
fn a_receiver_that_left_reentrantly_is_not_moved() {
    for inner_first in [true, false] {
        in_lane(|f| {
            let (c, _a) = if inner_first {
                let c = f.spot("C", 50.0, 90.0, Some(COPY));
                (c, f.spot("A", 0.0, 90.0, Some(COPY)))
            } else {
                let a = f.spot("A", 0.0, 90.0, Some(COPY));
                (f.spot("C", 50.0, 90.0, Some(COPY)), a)
            };
            let session = Rc::new(f.start(desktop(), AllowedActions::within(COPY)));
            let again = Rc::clone(&session);
            *c.on_enter.borrow_mut() = Some(Box::new(move || {
                let _ = again.pointer_moved(at(95.0), None);
            }));
            moved(&session, 10.0);
            moved(&session, 60.0);
            let log = logged(&f.log);
            let left = log.iter().position(|l| l == "A:left").expect("left");
            assert!(
                !log[left + 1..].iter().any(|l| l.starts_with("A:")),
                "inner_first {inner_first}: {log:?}"
            );
        });
    }
}

/// Neither a cancel nor an Escape made while a receiver takes the drop turns it into a cancelled
/// drag: the receiver has the item, and its source hears so.
///
/// Red-check: cancel a session whatever its drop is doing, and its source hears `Cancelled`.
/// ```diff
/// src/drag/owner.rs
/// -                entry.phase = DragPhase::Dropping;
///  accepted
/// @@
///  DragPhase::Dropping | DragPhase::Concluded { .. }
/// -            ) || entry.tracker.is_dropping()
/// +            )
/// @@
/// -    if running.stage_system || running.tracker.is_dropping() {
/// +    if running.stage_system {
/// ```
/// ```diff
/// src/drag/owner.rs
/// -                entry.phase = DragPhase::Dropping;
///  accepted
/// @@
/// -                    && !entry.tracker.is_dropping()
///  && matches!(
/// @@
/// -    if running.stage_system || running.tracker.is_dropping() {
/// +    if running.stage_system {
/// ```
#[test]
fn a_cancel_inside_the_drop_does_not_take_the_item_back() {
    for escape in [false, true] {
        in_lane(|f| {
            let spot = f.spot("R", 0.0, 100.0, Some(MOVE));
            let session = Rc::new(f.start(desktop(), AllowedActions::within(MOVE)));
            let (again, owner, source) = (Rc::clone(&session), Rc::clone(&f.owner), f.presentation);
            *spot.on_drop.borrow_mut() = Some(Box::new(move || {
                if escape {
                    assert!(!owner.cancel_on_escape(source), "nothing is left to cancel");
                } else {
                    let _ = again.cancel();
                }
            }));
            moved(&session, 10.0);
            assert_eq!(
                session.pointer_released(at(10.0), None),
                Ok(Some(DragOutcome::Dropped { action: MOVE }))
            );
            let log = logged(&f.log);
            assert_eq!(count(&f.log, "R:dropped MOVE"), 1, "{log:?}");
            assert_eq!(count(&f.log, ENDED_CANCELLED), 0, "{log:?}");
        });
    }
}

/// Escape cancels a drag the host has not handed to the OS yet.
///
/// Red-check: cancel only the drags that run in their window, and the OS is still asked to start it.
/// ```diff
/// src/drag/owner.rs
///  && !entry.tracker.is_dropping()
///  && matches!(
///  entry.phase,
///  DragPhase::Armed
///  | DragPhase::InWindow { .. }
/// -                            | DragPhase::EscalationPending
/// ```
#[test]
fn escape_cancels_a_drag_waiting_for_the_os() {
    in_lane(|f| {
        let web = window(Some(OsDragStart::AtStart));
        let session = f.start_with(
            web,
            AllowedActions::new(COPY, COPY),
            None,
            vec![DragItem::new().with_text("x")],
        );
        assert_eq!(session.stage(), Ok(DragStage::EscalationPending));
        assert!(f.owner.cancel_on_escape(f.presentation));
        assert_eq!(session.outcome(), Some(DragOutcome::Cancelled));
        assert!(f.owner.take_pending_os_drags().is_empty());
    });
}

fn entered(f: &Fixture, over: PresentationId, offer: &DataTransferOffer, x: f64) {
    f.deliver(
        over,
        DragDropEvent::Entered {
            offer: offer.clone(),
            allowed: COPY,
            position: Some(Point::new(x, 5.0)),
        },
    );
}

/// An OS drag that moves while the tree cannot answer a hit test is over what it was over: nobody
/// leaves, the OS keeps its answer, and the move is made once the tree answers.
///
/// Red-check: take no answer for an empty path, and the receiver is left and the OS refused.
/// ```diff
/// src/drag/owner.rs
///  Some(path) => receivers_on_path(path, position).ok(),
/// -            None => None,
/// +            None => Some(Vec::new()),
/// ```
#[test]
fn a_move_over_a_busy_tree_waits_for_an_answer() {
    in_lane(|f| {
        let _spot = f.spot("R", 0.0, 100.0, Some(COPY));
        let offer = f.text_offer();
        entered(f, f.presentation, &offer, 5.0);
        f.owner.deliver(
            f.presentation,
            DragDropEvent::Moved {
                id: offer.id(),
                allowed: COPY,
                position: Point::new(6.0, 5.0),
            },
            &mut |_, _| None,
        );
        let accepted = [(offer.id(), DropFeedback { accept: Some(COPY) })];
        assert_eq!(logged(&f.log), ["R:enter"], "nobody left");
        assert_eq!(*f.source.feedback.borrow(), accepted, "the answer stands");
        assert_eq!(f.owner.held_count(f.presentation), 1, "the move waits");
        assert_eq!(f.owner.resting_offer_count(f.presentation), 0);
        f.owner.release_next_held(f.presentation, &mut |at, kind| {
            f.hit.hit_test_at(at, kind).ok().map(|s| s.path().to_vec())
        });
        assert_eq!(logged(&f.log), ["R:enter", "R:move"]);
        assert_eq!(f.owner.held_count(f.presentation), 0);
    });
}

/// A resting drag is not rechecked against a tree that cannot answer.
///
/// Red-check: take no answer for an empty path, and the receiver is left.
/// ```diff
/// src/drag/owner.rs
/// -            let Some(Some(mut path)) = failure.invoke(|| hit(pos, pointer)) else {
/// +            let Some(mut path) = failure.invoke(|| hit(pos, pointer).unwrap_or_default()) else {
/// ```
#[test]
fn a_recheck_over_a_busy_tree_keeps_the_receivers() {
    in_lane(|f| {
        let _spot = f.spot("R", 0.0, 100.0, Some(COPY));
        let offer = f.text_offer();
        entered(f, f.presentation, &offer, 5.0);
        let _ = f
            .owner
            .recheck_resting_offers(f.presentation, &mut |_, _| None);
        assert_eq!(count(&f.log, "R:left"), 0, "{:?}", logged(&f.log));
    });
}

fn two_windows(f: &Fixture) -> (PresentationId, DataTransferOffer) {
    let second = presentation(2);
    f.owner.attach_presentation(
        second,
        WindowId::try_from_raw(2).expect("id"),
        f.hit.clone(),
    );
    let offer = f.text_offer();
    entered(f, second, &offer, 80.0);
    entered(f, f.presentation, &offer, 5.0);
    (second, offer)
}

/// What the receivers of a window the drag has left behind say is not the offer's answer.
///
/// Red-check: let any hover answer the OS, and the background window withdraws the answer.
/// ```diff
/// src/drag/sessions.rs
/// -        self.over == Some(presentation) && !self.record.requests.has_dropped()
/// +        (self.over == Some(presentation) || true) && !self.record.requests.has_dropped()
/// ```
#[test]
fn a_recheck_of_a_background_window_leaves_the_answer_standing() {
    in_lane(|f| {
        let _a = f.spot("A", 0.0, 50.0, Some(COPY));
        let _b = f.spot("B", 50.0, 100.0, Some(COPY));
        let (second, offer) = two_windows(f);
        let _ = f
            .owner
            .recheck_resting_offers(second, &mut |_, _| Some(Vec::new()));
        assert_eq!(
            f.source.feedback.borrow().last(),
            Some(&(offer.id(), DropFeedback { accept: Some(COPY) })),
            "{:?}",
            f.source.feedback.borrow()
        );
    });
}

/// Once an offer dropped, no hover of it answers the OS any more: not the window the OS last said
/// the drag is over, when the drop came through another one, and not when a hover receiver's own
/// callback re-entrantly triggers the drop before `update_incoming` checks `OfferState::answers`.
///
/// Red-check: ask only whose window the drag is over, in `OfferState::answers` or in
/// `accepting_gone`, and the OS hears one more answer while the drop is awaited.
/// ```diff
/// src/drag/sessions.rs
/// -        self.over == Some(presentation) && !self.record.requests.has_dropped()
/// +        self.over == Some(presentation)
/// ```
/// ```diff
/// src/drag/owner.rs
///  offer.answering == Some(presentation)
/// -                            && !offer.record.requests.has_dropped()
///  });
/// @@
/// -                .filter(|incoming| !incoming.dropped && !state.has_dropped(incoming.offer.id()))
/// +                .filter(|incoming| !incoming.dropped)
/// @@
///  if tracker.drop_begins() {
///  if let Some(offer) = state.offer_mut(id) {
/// -                        offer.answering = None;
/// ```
#[test]
fn no_feedback_follows_a_drop() {
    for unmounted in [false, true] {
        in_lane(|f| {
            let mut a = f.unregistered("A", Some(COPY), None);
            Rc::get_mut(&mut a).expect("sole").fetch_text = true;
            f.register(&a, 0.0, 50.0);
            let b = f.unregistered("B", Some(COPY), None);
            let ticket = f.register(&b, 50.0, 100.0);
            let (second, offer) = two_windows(f);
            entered(f, second, &offer, 80.0);
            f.deliver(
                f.presentation,
                DragDropEvent::Dropped {
                    id: offer.id(),
                    action: COPY,
                    position: None,
                },
            );
            assert!(
                f.source.concluded.borrow().is_empty(),
                "the fetch is in flight"
            );
            let before = f.source.feedback.borrow().len();
            if unmounted {
                f.dispatch
                    .unregister_local_payload(ticket)
                    .expect("registered");
                f.owner.withdraw_unregistered_answers();
            } else {
                let rechecked = f
                    .owner
                    .recheck_resting_offers(second, &mut |_, _| Some(Vec::new()));
                assert!(
                    !rechecked,
                    "a resting recheck ignores an offer already dropped on another window"
                );
                assert_eq!(
                    count(&f.log, "B:left"),
                    0,
                    "the dropped offer waits for conclude_resolved_drops rather than running hover callbacks"
                );
            }
            assert_eq!(
                f.source.feedback.borrow().len(),
                before,
                "unmounted: {unmounted}, {:?}",
                f.source.feedback.borrow()
            );
        });
    }

    // Re-entrant drop inside a hover callback (`drag_left` during `update_incoming` on `second`):
    // reaches `OfferState::answers` with `has_dropped() == true` and must send no OS feedback.
    in_lane(|f| {
        let mut a = f.unregistered("A", Some(COPY), None);
        Rc::get_mut(&mut a).expect("sole").fetch_text = true;
        f.register(&a, 0.0, 50.0);
        let b = f.unregistered("B", Some(COPY), None);
        f.register(&b, 50.0, 100.0);
        let (second, offer) = two_windows(f);
        let id = offer.id();
        entered(f, second, &offer, 80.0);

        let owner_cb = Rc::clone(&f.owner);
        let pres_a = f.presentation;
        *b.on_leave.borrow_mut() = Some(Box::new(move || {
            owner_cb.deliver(
                pres_a,
                DragDropEvent::Dropped {
                    id,
                    action: COPY,
                    position: None,
                },
                &mut |_, _| Some(Vec::new()),
            );
        }));

        let before = f.source.feedback.borrow().len();
        f.owner.deliver(
            second,
            DragDropEvent::Moved {
                id,
                allowed: COPY,
                position: Point::new(120.0, 10.0),
            },
            &mut |_, _| Some(Vec::new()),
        );
        assert_eq!(count(&f.log, "B:left"), 1, "B:left ran and delivered drop");
        assert!(
            f.source.concluded.borrow().is_empty(),
            "A's fetch is still in flight"
        );
        assert_eq!(
            f.source.feedback.borrow().len(),
            before,
            "OfferState::answers must suppress update_drop_feedback once drop occurred mid-update"
        );
    });
}

// --- Session lifecycle, re-entrant tracking, and multi-window offers -----------------------------

/// Delegates a window's behaviour to `inner` while placing a sibling window at `x >= 100.0`
/// (with `x >= 250.0` outside every window) so cross-window capture drags can be tested
/// directly in `flui-interaction`.
struct PlacedWindow {
    inner: Rc<dyn PlatformWindow>,
    sibling: WindowId,
}

impl PlatformWindow for PlacedWindow {
    fn id(&self) -> WindowId {
        self.inner.id()
    }
    fn state(&self) -> flui_platform::WindowState {
        self.inner.state()
    }
    fn gesture_geometry(
        &self,
    ) -> Result<Option<flui_platform::GestureGeometry>, flui_platform::PreferenceQueryError> {
        self.inner.gesture_geometry()
    }
    fn request_redraw(&self) {
        self.inner.request_redraw();
    }
    fn request_frame_at(&self, deadline: Option<EventTime>) {
        self.inner.request_frame_at(deadline);
    }
    fn redraw_requester(&self) -> Arc<dyn flui_platform::RedrawRequester> {
        self.inner.redraw_requester()
    }
    fn surface_target(&self) -> Arc<dyn flui_platform::SurfaceTarget> {
        self.inner.surface_target()
    }
    fn apply(
        &self,
        command: flui_platform::AdmittedCommand,
    ) -> Result<(), flui_platform::ApplyError> {
        self.inner.apply(command)
    }
    fn set_cursor(&self, cursor: &flui_platform::Cursor) -> Result<(), flui_platform::CursorError> {
        self.inner.set_cursor(cursor)
    }
    fn text_input(&self) -> Option<Rc<dyn flui_platform::PlatformTextInput>> {
        self.inner.text_input()
    }
    fn haptics(&self) -> Option<Rc<dyn flui_platform::haptics::PlatformHaptics>> {
        self.inner.haptics()
    }
    fn system_chrome(&self) -> Option<Rc<dyn flui_platform::PlatformSystemChrome>> {
        self.inner.system_chrome()
    }
    fn system_navigation(&self) -> Option<Rc<dyn flui_platform::PlatformSystemNavigation>> {
        self.inner.system_navigation()
    }
    fn drag_source(&self) -> Option<Rc<dyn PlatformDragSource>> {
        self.inner.drag_source()
    }
    fn window_at(&self, position: Point<f64>) -> flui_platform::WindowAt {
        if (100.0..250.0).contains(&position.x) {
            flui_platform::WindowAt::Window {
                window: self.sibling,
                position: Point::new(position.x - 100.0, position.y),
            }
        } else {
            flui_platform::WindowAt::Outside
        }
    }
    fn reveal_after_first_frame(&self) {
        self.inner.reveal_after_first_frame();
    }
    fn set_frame_rate_hint(&self, hint: flui_platform::FrameRateHint) -> Result<(), Unsupported> {
        self.inner.set_frame_rate_hint(hint)
    }
    fn set_input_regions(
        &self,
        regions: &[flui_platform::input::regions::InputRegion],
    ) -> Result<(), Unsupported> {
        self.inner.set_input_regions(regions)
    }
}

/// Probe that can toggle returning `Err(OwnerGone)` to simulate an unavailable hit test.
struct FallibleProbe {
    inner: Rc<Probe>,
    fail: Cell<bool>,
}

impl HitTestProbe for FallibleProbe {
    fn probe(
        &self,
        position: Offset<f64>,
        kind: PointerKind,
        result: &mut HitTestResult,
    ) -> Result<(), InteractionDispatchError> {
        if self.fail.get() {
            return Err(InteractionDispatchError::OwnerGone);
        }
        self.inner.probe(position, kind, result)
    }
}

#[test]
fn os_refusal_after_releasing_session_concludes_and_does_not_show_cursor() {
    in_lane(|f| {
        let w = window(Some(OsDragStart::AtStart));
        let tracker = flui_interaction::pointer::MouseTracker::new();
        let shown_cursors: Rc<RefCell<Vec<flui_platform::Cursor>>> = Rc::default();
        let shown_clone = Rc::clone(&shown_cursors);
        tracker.set_cursor_change_callback(Rc::new(move |_source, cursor| {
            shown_clone.borrow_mut().push(cursor.clone());
        }));
        let drag_and_drop = flui_interaction::drag::DragAndDrop::new(
            f.handle.clone(),
            f.presentation,
            Rc::downgrade(&w),
            &tracker,
        );
        let start = drag_and_drop
            .drag(
                vec![DragItem::new().with_text("payload")],
                AllowedActions::new(MOVE, MOVE),
            )
            .pointer(PointerSource::new(
                PointerId::try_from(1_u64).expect("pointer"),
                PointerKind::Mouse,
            ))
            .hit_test(f.hit.clone())
            .observer(Rc::new(Observer(Rc::clone(&f.log))));
        let session = f.handle.start(start).expect("drag starts");
        let mut pending = f.owner.take_pending_os_drags();
        assert_eq!(pending.len(), 1);
        let pending = pending.remove(0);
        let key = pending.key();
        drop(session);
        shown_cursors.borrow_mut().clear();

        let result = pending.start(None);
        assert_eq!(result, Err(NO_OS_DRAG));
        f.owner.os_drag_refused(key, NO_OS_DRAG);

        let log = logged(&f.log);
        assert!(
            log.iter().any(|line| line.starts_with("observer:refused")),
            "observer must hear of the refusal: {log:?}"
        );
        assert!(
            log.contains(&"observer:ended Cancelled".to_owned()),
            "released session must conclude as Cancelled on OS refusal: {log:?}"
        );
        assert!(
            !shown_cursors
                .borrow()
                .contains(&flui_platform::Cursor::Icon(
                    flui_platform::CursorIcon::Grabbing
                )),
            "released session must not install Grabbing cursor on OS refusal: {:?}",
            shown_cursors.borrow()
        );
        assert!(
            !f.owner.cancel_on_escape(f.presentation),
            "concluded session must not remain live in owner"
        );
    });
}

#[test]
fn cancel_hold_and_drop_inside_dropped_preserve_committed_drop_and_avoid_orphans() {
    // Subcase 1: session.cancel() inside in-window dropped() fails with SessionClosed.
    in_lane(|f| {
        let spot = f.spot("A", 0.0, 100.0, Some(MOVE));
        let w = desktop();
        let session = Rc::new(f.start(Rc::clone(&w), AllowedActions::within(MOVE)));
        assert_eq!(moved(&session, 10.0), MoveOutcome::Tracking(Some(MOVE)));

        let session_for_drop = Rc::clone(&session);
        let cancel_result = Rc::new(Cell::new(None));
        let cancel_result_for_drop = Rc::clone(&cancel_result);
        *spot.on_drop.borrow_mut() = Some(Box::new(move || {
            cancel_result_for_drop.set(Some(session_for_drop.cancel()));
        }));

        let outcome = session.pointer_released(at(10.0), None).expect("live");
        assert_eq!(outcome, Some(DragOutcome::Dropped { action: MOVE }));
        assert_eq!(
            cancel_result.get(),
            Some(Err(DragError::SessionClosed)),
            "cancel() inside dropped() must be rejected"
        );
        assert_eq!(
            session.outcome(),
            Some(DragOutcome::Dropped { action: MOVE })
        );
        let log = logged(&f.log);
        assert!(
            log.contains(&"observer:ended Dropped { action: TransferActions(MOVE) }".to_owned()),
            "observer must hear Dropped, never Cancelled: {log:?}"
        );
        assert!(!log.contains(&"observer:ended Cancelled".to_owned()));
    });

    // Subcase 2: drag_and_drop.hold() inside paste's dropped() stages a new hold without
    // cancelling the dropping transfer.
    in_lane(|f| {
        let spot = f.spot("A", 0.0, 100.0, Some(MOVE));
        let target = f.probe.spots.borrow()[0].2.clone();
        let w = desktop();
        let tracker = flui_interaction::pointer::MouseTracker::new();
        let drag_and_drop = Rc::new(flui_interaction::drag::DragAndDrop::new(
            f.handle.clone(),
            f.presentation,
            Rc::downgrade(&w),
            &tracker,
        ));
        let first_log: Log = Rc::default();
        let start1 = drag_and_drop
            .drag(
                vec![DragItem::new().with_value("first".to_owned())],
                AllowedActions::within(MOVE),
            )
            .observer(Rc::new(Observer(Rc::clone(&first_log))));
        let first_held = drag_and_drop.hold(start1, MOVE).expect("first held");

        let dnd_for_drop = Rc::clone(&drag_and_drop);
        let second_held_slot: Rc<RefCell<Option<DragSession>>> = Rc::default();
        let second_slot_for_drop = Rc::clone(&second_held_slot);
        *spot.on_drop.borrow_mut() = Some(Box::new(move || {
            let start2 = dnd_for_drop.drag(
                vec![DragItem::new().with_value("second".to_owned())],
                AllowedActions::within(COPY),
            );
            let second = dnd_for_drop.hold(start2, COPY).expect("second held");
            *second_slot_for_drop.borrow_mut() = Some(second);
        }));

        let pasted = drag_and_drop
            .paste(
                target,
                DragPoint {
                    global: at(10.0),
                    local: at(10.0),
                    time: None,
                },
            )
            .expect("paste succeeds");
        assert_eq!(pasted, MOVE);
        assert_eq!(
            first_held.outcome(),
            Some(DragOutcome::Dropped { action: MOVE })
        );
        assert!(!logged(&first_log).contains(&"observer:ended Cancelled".to_owned()));
        let second = second_held_slot
            .borrow_mut()
            .take()
            .expect("second hold stored");
        assert_eq!(second.outcome(), None);
    });

    // Subcase 3: Dropping DragSession handle inside paste's dropped() still concludes Dropped.
    in_lane(|f| {
        let spot = f.spot("A", 0.0, 100.0, Some(MOVE));
        let target = f.probe.spots.borrow()[0].2.clone();
        let w = desktop();
        let tracker = flui_interaction::pointer::MouseTracker::new();
        let drag_and_drop = flui_interaction::drag::DragAndDrop::new(
            f.handle.clone(),
            f.presentation,
            Rc::downgrade(&w),
            &tracker,
        );
        let first_log: Log = Rc::default();
        let start = drag_and_drop
            .drag(
                vec![DragItem::new().with_value("x".to_owned())],
                AllowedActions::within(MOVE),
            )
            .observer(Rc::new(Observer(Rc::clone(&first_log))));
        let held_cell = Rc::new(RefCell::new(Some(
            drag_and_drop.hold(start, MOVE).expect("held"),
        )));
        let held_for_drop = Rc::clone(&held_cell);
        *spot.on_drop.borrow_mut() = Some(Box::new(move || {
            let _ = held_for_drop.borrow_mut().take();
        }));
        assert_eq!(
            drag_and_drop.paste(
                target,
                DragPoint {
                    global: at(10.0),
                    local: at(10.0),
                    time: None,
                },
            ),
            Some(MOVE)
        );
        assert!(
            logged(&first_log)
                .contains(&"observer:ended Dropped { action: TransferActions(MOVE) }".to_owned())
        );
    });

    // Subcase 4: Re-entrant `hold()` inside a declining receiver's `drag_entered` cancels the
    // superseded transfer rather than leaving it orphaned.
    in_lane(|f| {
        let declining = f.spot("Decline", 0.0, 100.0, None);
        let target = f.probe.spots.borrow()[0].2.clone();
        let w = desktop();
        let tracker = flui_interaction::pointer::MouseTracker::new();
        let drag_and_drop = Rc::new(flui_interaction::drag::DragAndDrop::new(
            f.handle.clone(),
            f.presentation,
            Rc::downgrade(&w),
            &tracker,
        ));
        let start1 = drag_and_drop.drag(
            vec![DragItem::new().with_value("first".to_owned())],
            AllowedActions::within(COPY),
        );
        let first = drag_and_drop.hold(start1, COPY).expect("first held");
        let dnd_for_enter = Rc::clone(&drag_and_drop);
        let second_slot: Rc<RefCell<Option<DragSession>>> = Rc::default();
        let second_for_enter = Rc::clone(&second_slot);
        *declining.on_enter.borrow_mut() = Some(Box::new(move || {
            let start2 = dnd_for_enter.drag(
                vec![DragItem::new().with_value("second".to_owned())],
                AllowedActions::within(COPY),
            );
            *second_for_enter.borrow_mut() = Some(dnd_for_enter.hold(start2, COPY).expect("s2"));
        }));

        assert_eq!(
            drag_and_drop.paste(
                target,
                DragPoint {
                    global: at(10.0),
                    local: at(10.0),
                    time: None,
                },
            ),
            None
        );
        assert_eq!(
            first.outcome(),
            Some(DragOutcome::Cancelled),
            "superseded held transfer must be cancelled, never orphaned"
        );
        assert_eq!(second_slot.borrow().as_ref().expect("s2").outcome(), None);
    });
}

#[test]
fn escape_cancels_pending_escalation_cross_window_hover_and_held_transfer() {
    // Subcase 1: EscalationPending cancelled by Escape.
    in_lane(|f| {
        let w = window(Some(OsDragStart::AtStart));
        let session = f.start_with(
            w,
            AllowedActions::new(MOVE, MOVE),
            None,
            vec![DragItem::new().with_text("payload")],
        );
        assert!(f.owner.has_pending_os_drags());
        assert!(f.owner.cancel_on_escape(f.presentation));
        assert_eq!(session.outcome(), Some(DragOutcome::Cancelled));
        assert!(!f.owner.has_pending_os_drags());
    });

    // Subcase 2: Runtime-held transfer started in window 1 cancelled by Escape in window 2.
    in_lane(|f| {
        let second = presentation(2);
        f.owner.attach_presentation(
            second,
            WindowId::try_from_raw(2).expect("window id"),
            f.hit.clone(),
        );
        let w = desktop();
        let tracker = flui_interaction::pointer::MouseTracker::new();
        let drag_and_drop = flui_interaction::drag::DragAndDrop::new(
            f.handle.clone(),
            f.presentation,
            Rc::downgrade(&w),
            &tracker,
        );
        let start = drag_and_drop.drag(
            vec![DragItem::new().with_value("held".to_owned())],
            AllowedActions::within(MOVE),
        );
        let held = drag_and_drop.hold(start, MOVE).expect("held");
        assert!(f.owner.cancel_on_escape(second));
        assert_eq!(held.outcome(), Some(DragOutcome::Cancelled));
    });

    // Subcase 3: Non-held in-window drag from window 1 hovering window 2 is cancelled by Escape
    // in window 2, and moving outside all windows resets `entry.over` so Escape in window 2 no
    // longer cancels it.
    in_lane(|f| {
        let sibling_pres = presentation(2);
        let sibling_win_id = WindowId::try_from_raw(2).expect("window id");
        let probe_b = Rc::new(Probe {
            spots: RefCell::new(Vec::new()),
            popup: Cell::new(None),
            busy: Cell::new(false),
        });
        let hit_b = HitTestHandle::new(f.dispatch.clone(), probe_b.clone());
        f.owner
            .attach_presentation(sibling_pres, sibling_win_id, hit_b);
        let spot_b = f.unregistered("B", Some(MOVE), None);
        let target_b = f
            .dispatch
            .register_local_payload(Rc::new(DropReceiverSlot(spot_b)))
            .expect("active lane");
        probe_b.spots.borrow_mut().push((0.0, 100.0, target_b));

        let placed: Rc<dyn PlatformWindow> = Rc::new(PlacedWindow {
            inner: window(None),
            sibling: sibling_win_id,
        });
        let session = f.start(Rc::clone(&placed), AllowedActions::within(MOVE));
        assert_eq!(moved(&session, 110.0), MoveOutcome::Tracking(Some(MOVE)));
        assert!(
            f.owner.cancel_on_escape(sibling_pres),
            "Escape in hovered sibling window must cancel the drag"
        );
        assert_eq!(session.outcome(), Some(DragOutcome::Cancelled));

        // Second drag: hover sibling, then move outside all windows (Over::Beyond);
        // `entry.over` resets to source, so Escape in sibling must not cancel it.
        let session2 = f.start(placed, AllowedActions::within(MOVE));
        assert_eq!(moved(&session2, 110.0), MoveOutcome::Tracking(Some(MOVE)));
        assert_eq!(moved(&session2, 300.0), MoveOutcome::Tracking(None));
        assert!(
            !f.owner.cancel_on_escape(sibling_pres),
            "after moving Beyond, Escape in previously hovered sibling must not cancel"
        );
        assert_eq!(session2.outcome(), None);
    });
}

#[test]
fn escalation_pending_move_returns_escalating_and_release_clears_pending() {
    // Subcase 1: pointer_moved returns Escalating without observer:moved; release clears pending.
    in_lane(|f| {
        let w = window(Some(OsDragStart::AtStart));
        let session = f.start_with(
            w,
            AllowedActions::new(MOVE, MOVE),
            None,
            vec![DragItem::new().with_text("payload")],
        );
        assert!(f.owner.has_pending_os_drags());
        assert_eq!(moved(&session, 15.0), MoveOutcome::Escalating);
        assert!(!logged(&f.log).contains(&"observer:moved".to_owned()));
        assert_eq!(
            session.pointer_released(at(15.0), None).expect("live"),
            Some(DragOutcome::Cancelled)
        );
        assert!(!f.owner.has_pending_os_drags());
        assert!(f.owner.take_pending_os_drags().is_empty());
    });

    // Subcase 2: release_session after escalate's drag_left panics still clears state.pending.
    in_lane(|f| {
        let a = f.spot("A", 0.0, 100.0, Some(COPY));
        *a.on_leave.borrow_mut() = Some(Box::new(|| {
            panic!("escalate leave panic");
        }));
        let w = desktop();
        let session = f.start_with(
            w,
            AllowedActions::new(COPY, COPY),
            None,
            vec![DragItem::new().with_text("payload")],
        );
        assert_eq!(moved(&session, 10.0), MoveOutcome::Tracking(Some(COPY)));
        assert!(
            catch_unwind(AssertUnwindSafe(|| {
                let _ = session.pointer_released(Offset::new(200.0, 10.0), None);
            }))
            .is_err()
        );
        assert!(
            !f.owner.has_pending_os_drags(),
            "conclude must clear pending OS drags after escalate leave panic"
        );
    });
}

#[test]
fn panicking_cursor_in_start_does_not_leak_and_declined_paste_leave_panic_keeps_held() {
    // Subcase 1: Panicking cursor callback during DragHandle::start must not leak Entry.
    in_lane(|f| {
        let w = desktop();
        let tracker = flui_interaction::pointer::MouseTracker::new();
        tracker.set_cursor_change_callback(Rc::new(|_source, _cursor| {
            panic!("cursor callback failed");
        }));
        let drag_and_drop = flui_interaction::drag::DragAndDrop::new(
            f.handle.clone(),
            f.presentation,
            Rc::downgrade(&w),
            &tracker,
        );
        let start = drag_and_drop
            .drag(
                vec![DragItem::new().with_value("payload".to_owned())],
                AllowedActions::within(MOVE),
            )
            .pointer(PointerSource::new(
                PointerId::try_from(1_u64).expect("pointer"),
                PointerKind::Mouse,
            ))
            .hit_test(f.hit.clone());
        assert!(
            catch_unwind(AssertUnwindSafe(|| {
                let _ = f.handle.start(start);
            }))
            .is_err()
        );
        assert!(
            !f.owner.cancel_on_escape(f.presentation),
            "panicked start must not leave a leaked live session in owner"
        );
    });

    // Subcase 2: Declining receiver panicking in drag_left during paste must keep transfer held.
    in_lane(|f| {
        let declining = f.spot("Decline", 0.0, 50.0, None);
        let accepting = f.spot("Accept", 50.0, 100.0, Some(COPY));
        let decline_target = f.probe.spots.borrow()[0].2.clone();
        let accept_target = f.probe.spots.borrow()[1].2.clone();
        let _keep = (&declining, &accepting);
        *declining.on_leave.borrow_mut() = Some(Box::new(|| {
            panic!("declining leave failed");
        }));

        let w = desktop();
        let tracker = flui_interaction::pointer::MouseTracker::new();
        let drag_and_drop = flui_interaction::drag::DragAndDrop::new(
            f.handle.clone(),
            f.presentation,
            Rc::downgrade(&w),
            &tracker,
        );
        let start = drag_and_drop.drag(
            vec![DragItem::new().with_value("keep-me".to_owned())],
            AllowedActions::within(COPY),
        );
        let held = drag_and_drop.hold(start, COPY).expect("held");

        assert!(
            catch_unwind(AssertUnwindSafe(|| {
                let _ = drag_and_drop.paste(
                    decline_target,
                    DragPoint {
                        global: at(10.0),
                        local: at(10.0),
                        time: None,
                    },
                );
            }))
            .is_err()
        );
        assert_eq!(held.outcome(), None);
        let pasted = drag_and_drop
            .paste(
                accept_target,
                DragPoint {
                    global: at(60.0),
                    local: at(60.0),
                    time: None,
                },
            )
            .expect("second paste succeeds");
        assert_eq!(pasted, COPY);
    });
}

#[test]
fn move_escalate_leave_hovered_and_accepting_gone_sync_phase_and_cursor() {
    // Subcase 1: Panicking move off MOVE-accepting A onto declining B updates BOTH cursor
    // (`NoDrop`) AND `entry.phase` (`None`, observed directly via failing hit_test).
    in_lane(|f| {
        let a = f.spot("A", 0.0, 50.0, Some(MOVE));
        let _b = f.spot("B", 50.0, 100.0, None);
        *a.on_leave.borrow_mut() = Some(Box::new(|| {
            panic!("leave panic during move to declining");
        }));

        let fallible = Rc::new(FallibleProbe {
            inner: Rc::clone(&f.probe),
            fail: Cell::new(false),
        });
        let hit = HitTestHandle::new(f.dispatch.clone(), fallible.clone());

        let w = desktop();
        let tracker = flui_interaction::pointer::MouseTracker::new();
        let shown: Rc<RefCell<Vec<flui_platform::Cursor>>> = Rc::default();
        let shown_clone = Rc::clone(&shown);
        tracker.set_cursor_change_callback(Rc::new(move |_source, cursor| {
            shown_clone.borrow_mut().push(cursor.clone());
        }));
        let drag_and_drop = flui_interaction::drag::DragAndDrop::new(
            f.handle.clone(),
            f.presentation,
            Rc::downgrade(&w),
            &tracker,
        );
        let start = drag_and_drop
            .drag(
                vec![DragItem::new().with_value("payload".to_owned())],
                AllowedActions::within(COPY | MOVE),
            )
            .pointer(PointerSource::new(
                PointerId::try_from(1_u64).expect("pointer"),
                PointerKind::Mouse,
            ))
            .hit_test(hit);
        let session = f.handle.start(start).expect("drag starts");
        assert_eq!(moved(&session, 10.0), MoveOutcome::Tracking(Some(MOVE)));

        // Verify hit_test error preserves `running.accepted` (MOVE).
        fallible.fail.set(true);
        assert_eq!(
            moved(&session, 15.0),
            MoveOutcome::Tracking(Some(MOVE)),
            "hit_test error must keep current accepted action"
        );
        fallible.fail.set(false);

        assert!(
            catch_unwind(AssertUnwindSafe(|| {
                let _ = session.pointer_moved(at(60.0), None);
            }))
            .is_err()
        );
        assert_eq!(
            shown.borrow().last(),
            Some(&flui_platform::Cursor::Icon(
                flui_platform::CursorIcon::NoDrop
            ))
        );
        // Observe `entry.phase` directly without running `tracker.update`: must be `None`, not `MOVE`.
        fallible.fail.set(true);
        assert_eq!(
            moved(&session, 65.0),
            MoveOutcome::Tracking(None),
            "entry.phase must be cleared to None after panicking move onto declining B"
        );
    });

    // Subcase 2: Panicking move off MOVE-accepting A onto COPY-accepting C updates BOTH cursor
    // (`Copy`, distinct from `Grabbing`) AND `entry.phase` (`Some(COPY)`).
    in_lane(|f| {
        let a = f.spot("A", 0.0, 50.0, Some(MOVE));
        let _c = f.spot("C", 50.0, 100.0, Some(COPY));
        *a.on_leave.borrow_mut() = Some(Box::new(|| {
            panic!("leave panic during move to COPY receiver");
        }));

        let fallible = Rc::new(FallibleProbe {
            inner: Rc::clone(&f.probe),
            fail: Cell::new(false),
        });
        let hit = HitTestHandle::new(f.dispatch.clone(), fallible.clone());

        let w = desktop();
        let tracker = flui_interaction::pointer::MouseTracker::new();
        let shown: Rc<RefCell<Vec<flui_platform::Cursor>>> = Rc::default();
        let shown_clone = Rc::clone(&shown);
        tracker.set_cursor_change_callback(Rc::new(move |_source, cursor| {
            shown_clone.borrow_mut().push(cursor.clone());
        }));
        let drag_and_drop = flui_interaction::drag::DragAndDrop::new(
            f.handle.clone(),
            f.presentation,
            Rc::downgrade(&w),
            &tracker,
        );
        let start = drag_and_drop
            .drag(
                vec![DragItem::new().with_value("payload".to_owned())],
                AllowedActions::within(COPY | MOVE),
            )
            .pointer(PointerSource::new(
                PointerId::try_from(1_u64).expect("pointer"),
                PointerKind::Mouse,
            ))
            .hit_test(hit);
        let session = f.handle.start(start).expect("drag starts");
        assert_eq!(moved(&session, 10.0), MoveOutcome::Tracking(Some(MOVE)));
        assert_eq!(
            shown.borrow().last(),
            Some(&flui_platform::Cursor::Icon(
                flui_platform::CursorIcon::Grabbing
            ))
        );

        assert!(
            catch_unwind(AssertUnwindSafe(|| {
                let _ = session.pointer_moved(at(60.0), None);
            }))
            .is_err()
        );
        assert_eq!(
            shown.borrow().last(),
            Some(&flui_platform::Cursor::Icon(
                flui_platform::CursorIcon::Copy
            )),
            "cursor must update from Grabbing to Copy even when A.drag_left panicked"
        );
        fallible.fail.set(true);
        assert_eq!(
            moved(&session, 65.0),
            MoveOutcome::Tracking(Some(COPY)),
            "entry.phase must hold C's COPY acceptance after panicking leave of A"
        );
    });

    // Subcase 3: Receiver panicking in drag_left during escalate still hides the cursor override.
    in_lane(|f| {
        let a = f.spot("A", 0.0, 100.0, Some(COPY));
        *a.on_leave.borrow_mut() = Some(Box::new(|| {
            panic!("leave panic during escalate");
        }));

        let w = desktop();
        let tracker = flui_interaction::pointer::MouseTracker::new();
        let shown: Rc<RefCell<Vec<flui_platform::Cursor>>> = Rc::default();
        let shown_clone = Rc::clone(&shown);
        tracker.set_cursor_change_callback(Rc::new(move |_source, cursor| {
            shown_clone.borrow_mut().push(cursor.clone());
        }));
        let drag_and_drop = flui_interaction::drag::DragAndDrop::new(
            f.handle.clone(),
            f.presentation,
            Rc::downgrade(&w),
            &tracker,
        );
        let start = drag_and_drop
            .drag(
                vec![DragItem::new().with_text("payload")],
                AllowedActions::new(COPY, COPY),
            )
            .pointer(PointerSource::new(
                PointerId::try_from(1_u64).expect("pointer"),
                PointerKind::Mouse,
            ))
            .hit_test(f.hit.clone());
        let session = f.handle.start(start).expect("drag starts");
        assert_eq!(moved(&session, 10.0), MoveOutcome::Tracking(Some(COPY)));
        shown.borrow_mut().clear();

        assert!(
            catch_unwind(AssertUnwindSafe(|| {
                let _ = session.pointer_moved(Offset::new(200.0, 10.0), None);
            }))
            .is_err()
        );
        assert_eq!(
            shown.borrow().last(),
            Some(&flui_platform::Cursor::Icon(
                flui_platform::CursorIcon::Default
            )),
            "cursor override must be hidden when drag_left panics during escalate"
        );
    });

    // Subcase 4: `leave_hovered` (detaching hovered sibling window) resets cursor to Grabbing
    // even when `drag_left` panics, and does NOT re-show a cursor if `drag_left` cancelled the
    // session.
    in_lane(|f| {
        let sibling_pres = presentation(2);
        let sibling_win_id = WindowId::try_from_raw(2).expect("window id");
        let probe_b = Rc::new(Probe {
            spots: RefCell::new(Vec::new()),
            popup: Cell::new(None),
            busy: Cell::new(false),
        });
        let hit_b = HitTestHandle::new(f.dispatch.clone(), probe_b.clone());
        f.owner
            .attach_presentation(sibling_pres, sibling_win_id, hit_b);
        let spot_b = f.unregistered("B", Some(COPY), None);
        *spot_b.on_leave.borrow_mut() = Some(Box::new(|| {
            panic!("sibling drag_left panic");
        }));
        let target_b = f
            .dispatch
            .register_local_payload(Rc::new(DropReceiverSlot(spot_b)))
            .expect("active lane");
        probe_b.spots.borrow_mut().push((0.0, 100.0, target_b));

        let placed: Rc<dyn PlatformWindow> = Rc::new(PlacedWindow {
            inner: window(None),
            sibling: sibling_win_id,
        });
        let tracker = flui_interaction::pointer::MouseTracker::new();
        let shown: Rc<RefCell<Vec<flui_platform::Cursor>>> = Rc::default();
        let shown_clone = Rc::clone(&shown);
        tracker.set_cursor_change_callback(Rc::new(move |_source, cursor| {
            shown_clone.borrow_mut().push(cursor.clone());
        }));
        let drag_and_drop = flui_interaction::drag::DragAndDrop::new(
            f.handle.clone(),
            f.presentation,
            Rc::downgrade(&placed),
            &tracker,
        );
        let start = drag_and_drop
            .drag(
                vec![DragItem::new().with_value("payload".to_owned())],
                AllowedActions::within(COPY),
            )
            .pointer(PointerSource::new(
                PointerId::try_from(1_u64).expect("pointer"),
                PointerKind::Mouse,
            ))
            .hit_test(f.hit.clone());
        let session = f.handle.start(start).expect("drag starts");
        assert_eq!(moved(&session, 110.0), MoveOutcome::Tracking(Some(COPY)));
        assert_eq!(
            shown.borrow().last(),
            Some(&flui_platform::Cursor::Icon(
                flui_platform::CursorIcon::Copy
            ))
        );

        assert!(
            catch_unwind(AssertUnwindSafe(|| {
                f.owner.detach_presentation(sibling_pres);
            }))
            .is_err()
        );
        assert_eq!(
            shown.borrow().last(),
            Some(&flui_platform::Cursor::Icon(
                flui_platform::CursorIcon::Grabbing
            )),
            "leave_hovered must reset cursor to Grabbing even if sibling drag_left panics"
        );
        drop(session);

        // Second case: sibling drag_left cancels the session -> leave_hovered must not show
        // Grabbing after `conclude` hid the cursor.
        let sibling_pres2 = presentation(3);
        let sibling_win_id2 = WindowId::try_from_raw(3).expect("window id");
        let probe_c = Rc::new(Probe {
            spots: RefCell::new(Vec::new()),
            popup: Cell::new(None),
            busy: Cell::new(false),
        });
        let hit_c = HitTestHandle::new(f.dispatch.clone(), probe_c.clone());
        f.owner
            .attach_presentation(sibling_pres2, sibling_win_id2, hit_c);
        let spot_c = f.unregistered("C", Some(COPY), None);
        let target_c = f
            .dispatch
            .register_local_payload(Rc::new(DropReceiverSlot(spot_c.clone())))
            .expect("active lane");
        probe_c.spots.borrow_mut().push((0.0, 100.0, target_c));

        let placed2: Rc<dyn PlatformWindow> = Rc::new(PlacedWindow {
            inner: window(None),
            sibling: sibling_win_id2,
        });
        let drag_and_drop2 = flui_interaction::drag::DragAndDrop::new(
            f.handle.clone(),
            f.presentation,
            Rc::downgrade(&placed2),
            &tracker,
        );
        let start2 = drag_and_drop2
            .drag(
                vec![DragItem::new().with_value("payload".to_owned())],
                AllowedActions::within(COPY),
            )
            .pointer(PointerSource::new(
                PointerId::try_from(1_u64).expect("pointer"),
                PointerKind::Mouse,
            ))
            .hit_test(f.hit.clone());
        let session2 = Rc::new(f.handle.start(start2).expect("drag starts"));
        let session2_for_leave = Rc::clone(&session2);
        *spot_c.on_leave.borrow_mut() = Some(Box::new(move || {
            let _ = session2_for_leave.cancel();
        }));
        assert_eq!(moved(&session2, 110.0), MoveOutcome::Tracking(Some(COPY)));
        shown.borrow_mut().clear();

        f.owner.detach_presentation(sibling_pres2);
        assert_eq!(
            shown.borrow().last(),
            Some(&flui_platform::Cursor::Icon(
                flui_platform::CursorIcon::Default
            )),
            "leave_hovered must not re-show Grabbing after drag_left cancelled the session"
        );
    });

    // Subcase 5: `accepting_gone(Hovered::Session)` resets cursor from Copy to Grabbing when
    // the accepting receiver unregisters before `tick`.
    in_lane(|f| {
        let a = f.unregistered("A", Some(COPY), None);
        let ticket = f.register(&a, 0.0, 100.0);
        let w = desktop();
        let tracker = flui_interaction::pointer::MouseTracker::new();
        let shown: Rc<RefCell<Vec<flui_platform::Cursor>>> = Rc::default();
        let shown_clone = Rc::clone(&shown);
        tracker.set_cursor_change_callback(Rc::new(move |_source, cursor| {
            shown_clone.borrow_mut().push(cursor.clone());
        }));
        let drag_and_drop = flui_interaction::drag::DragAndDrop::new(
            f.handle.clone(),
            f.presentation,
            Rc::downgrade(&w),
            &tracker,
        );
        let start = drag_and_drop
            .drag(
                vec![DragItem::new().with_value("payload".to_owned())],
                AllowedActions::within(COPY),
            )
            .pointer(PointerSource::new(
                PointerId::try_from(1_u64).expect("pointer"),
                PointerKind::Mouse,
            ))
            .hit_test(f.hit.clone());
        let session = f.handle.start(start).expect("drag starts");
        assert_eq!(moved(&session, 10.0), MoveOutcome::Tracking(Some(COPY)));
        assert_eq!(
            shown.borrow().last(),
            Some(&flui_platform::Cursor::Icon(
                flui_platform::CursorIcon::Copy
            ))
        );

        f.dispatch
            .unregister_local_payload(ticket)
            .expect("unregister");
        f.owner.tick(EventTime::from_nanos(1_000_000));
        assert_eq!(
            shown.borrow().last(),
            Some(&flui_platform::Cursor::Icon(
                flui_platform::CursorIcon::Grabbing
            )),
            "accepting_gone must reset in-window cursor from Copy to Grabbing"
        );
    });
}

#[test]
fn drop_tracker_reentrant_move_enter_spring_autoscroll_and_leave_unregistered() {
    // Subcase 1: drag_left re-entrantly moves onto entering B -> exact `["B:enter"]`.
    in_lane(|f| {
        let a = f.spot("A", 0.0, 50.0, Some(COPY));
        let _b = f.spot("B", 50.0, 100.0, Some(COPY));
        let w = desktop();
        let session = Rc::new(f.start(Rc::clone(&w), AllowedActions::within(COPY)));
        assert_eq!(moved(&session, 10.0), MoveOutcome::Tracking(Some(COPY)));

        let reentered = Rc::new(Cell::new(false));
        let session_for_leave = Rc::clone(&session);
        let reentered_for_leave = Rc::clone(&reentered);
        *a.on_leave.borrow_mut() = Some(Box::new(move || {
            if !reentered_for_leave.replace(true) {
                let _ = session_for_leave.pointer_moved(at(65.0), None);
            }
        }));

        let _ = moved(&session, 60.0);
        let log = logged(&f.log);
        let b_events: Vec<&str> = log
            .iter()
            .map(String::as_str)
            .filter(|e| e.starts_with("B:"))
            .collect();
        assert_eq!(
            b_events,
            ["B:enter"],
            "B must receive enter exactly once with no premature move: {log:?}"
        );
    });

    // Subcase 2: drag_left re-entrantly moves off staying S -> no S:move after S:left.
    in_lane(|f| {
        let a = f.spot("A", 0.0, 30.0, Some(COPY));
        let _s = f.spot("S", 0.0, 60.0, Some(COPY));
        let w = desktop();
        let session = Rc::new(f.start(Rc::clone(&w), AllowedActions::within(COPY)));
        assert_eq!(moved(&session, 10.0), MoveOutcome::Tracking(Some(COPY)));

        let reentered = Rc::new(Cell::new(false));
        let session_for_leave = Rc::clone(&session);
        let reentered_for_leave = Rc::clone(&reentered);
        *a.on_leave.borrow_mut() = Some(Box::new(move || {
            if !reentered_for_leave.replace(true) {
                let _ = session_for_leave.pointer_moved(at(90.0), None);
            }
        }));

        let _ = moved(&session, 40.0);
        let log = logged(&f.log);
        let s_left_idx = log.iter().position(|e| e == "S:left").expect("S left");
        assert!(
            !log[s_left_idx + 1..].iter().any(|e| e == "S:move"),
            "S must never receive move after left: {log:?}"
        );
    });

    // Subcase 3: Re-entrant move during `drag_entered` still hitting A skips premature
    // `drag_moved`, keeps acceptance, and respects narrowed `allowed` from a newer OS move.
    in_lane(|f| {
        let a = f.spot("A", 0.0, 100.0, Some(COPY));
        let w = desktop();
        let session = Rc::new(f.start(Rc::clone(&w), AllowedActions::within(COPY)));

        let reentered = Rc::new(Cell::new(false));
        let session_for_enter = Rc::clone(&session);
        let reentered_for_enter = Rc::clone(&reentered);
        *a.on_enter.borrow_mut() = Some(Box::new(move || {
            if !reentered_for_enter.replace(true) {
                let _ = session_for_enter.pointer_moved(at(20.0), None);
            }
        }));

        assert_eq!(moved(&session, 10.0), MoveOutcome::Tracking(Some(COPY)));
        assert_eq!(count(&f.log, "A:enter"), 1);
        assert_eq!(count(&f.log, "A:move"), 0);
        assert_eq!(
            session.pointer_released(at(20.0), None).expect("live"),
            Some(DragOutcome::Dropped { action: COPY })
        );
    });

    // Subcase 3b: Re-entrant OS move narrowing `allowed` during `drag_entered` prevents
    // promoting a now-forbidden action.
    in_lane(|f| {
        let a = f.spot("A", 0.0, 100.0, Some(MOVE));
        let offer = f.text_offer();
        let id = offer.id();
        let owner_for_enter = Rc::clone(&f.owner);
        let hit_for_enter = f.hit.clone();
        let pres = f.presentation;
        let reentered = Rc::new(Cell::new(false));
        let reentered_for_enter = Rc::clone(&reentered);
        *a.on_enter.borrow_mut() = Some(Box::new(move || {
            if !reentered_for_enter.replace(true) {
                owner_for_enter.deliver(
                    pres,
                    DragDropEvent::Moved {
                        id,
                        allowed: COPY,
                        position: Point::new(20.0, 10.0),
                    },
                    &mut |pos, kind| {
                        hit_for_enter
                            .hit_test_at(pos, kind)
                            .ok()
                            .map(|s| s.path().to_vec())
                    },
                );
            }
        }));

        f.deliver(
            f.presentation,
            DragDropEvent::Entered {
                offer,
                allowed: COPY | MOVE,
                position: Some(Point::new(10.0, 10.0)),
            },
        );
        assert!(reentered.get());
        assert_eq!(
            f.source.feedback.borrow().last().map(|(_, fb)| fb.accept),
            Some(None),
            "re-entrant move narrowing allowed to COPY must prevent promoting MOVE"
        );

        f.deliver(
            f.presentation,
            DragDropEvent::Dropped {
                id,
                action: MOVE,
                position: Some(Point::new(20.0, 10.0)),
            },
        );
        assert_eq!(
            count(&f.log, "A:drop"),
            0,
            "forbidden MOVE action must not be delivered on drop"
        );
    });

    // Subcase 4: Re-entrant leave + re-enter during `drag_entered` does not fire duplicate enter.
    in_lane(|f| {
        let a = f.spot("A", 0.0, 50.0, Some(COPY));
        let w = desktop();
        let session = Rc::new(f.start(Rc::clone(&w), AllowedActions::within(COPY)));

        let reentered = Rc::new(Cell::new(false));
        let session_for_enter = Rc::clone(&session);
        let reentered_for_enter = Rc::clone(&reentered);
        *a.on_enter.borrow_mut() = Some(Box::new(move || {
            if !reentered_for_enter.replace(true) {
                let _ = session_for_enter.pointer_moved(at(80.0), None);
                let _ = session_for_enter.pointer_moved(at(20.0), None);
            }
        }));

        assert_eq!(moved(&session, 10.0), MoveOutcome::Tracking(Some(COPY)));
        assert_eq!(count(&f.log, "A:enter"), 1);
        assert_eq!(count(&f.log, "A:left"), 0);
    });

    // Subcase 5: Re-entrant move in `spring_loaded` skips R2's spring_loaded.
    in_lane(|f| {
        let r1 = f.spring_spot(
            "R1",
            0.0,
            50.0,
            Some(COPY),
            Some(SpringLoading {
                delay: Duration::ZERO,
            }),
        );
        let _r2 = f.spring_spot(
            "R2",
            0.0,
            50.0,
            Some(COPY),
            Some(SpringLoading {
                delay: Duration::ZERO,
            }),
        );
        let w = desktop();
        let session = Rc::new(f.start(Rc::clone(&w), AllowedActions::within(COPY)));
        assert_eq!(moved(&session, 10.0), MoveOutcome::Tracking(Some(COPY)));

        let session_for_spring = Rc::clone(&session);
        *r1.on_spring.borrow_mut() = Some(Box::new(move || {
            let _ = session_for_spring.pointer_moved(at(80.0), None);
        }));

        f.owner.tick(EventTime::from_nanos(1_000_000));
        assert_eq!(count(&f.log, "R1:spring"), 1);
        assert_eq!(count(&f.log, "R2:spring"), 0);
    });

    // Subcase 6: Separate autoscroll-only case (no spring_loading) where `r1.on_autoscroll`
    // re-entrantly moves off R2 and returns `Idle` -> R1:autoscroll runs, R2:autoscroll does NOT.
    in_lane(|f| {
        let r1 = f.spot("R1", 0.0, 50.0, Some(COPY));
        let r2 = f.spot("R2", 0.0, 50.0, Some(COPY));
        let w = desktop();
        let session = Rc::new(f.start(Rc::clone(&w), AllowedActions::within(COPY)));
        assert_eq!(moved(&session, 10.0), MoveOutcome::Tracking(Some(COPY)));

        let session_for_scroll = Rc::clone(&session);
        *r1.on_autoscroll.borrow_mut() = Some(Box::new(move |_| {
            let _ = session_for_scroll.pointer_moved(at(80.0), None);
            Autoscroll::Idle
        }));
        *r2.on_autoscroll.borrow_mut() = Some(Box::new(|_| Autoscroll::Scrolling));

        f.owner.tick(EventTime::from_nanos(1_000_000));
        let log = logged(&f.log);
        assert!(
            log.iter().any(|e| e.starts_with("R1:autoscroll")),
            "R1 autoscroll must actually run: {log:?}"
        );
        assert!(
            !log.iter().any(|e| e.starts_with("R2:autoscroll")),
            "R2 autoscroll must not run after R1 moved off R2: {log:?}"
        );
    });

    // Subcase 7: leave_unregistered delivers drag_left to R2 even when R1 cancels the drag.
    in_lane(|f| {
        let r1 = f.unregistered("R1", Some(COPY), None);
        let r2 = f.unregistered("R2", Some(COPY), None);
        let t1 = f.register(&r1, 0.0, 100.0);
        let t2 = f.register(&r2, 0.0, 100.0);
        let w = desktop();
        let session = Rc::new(f.start(Rc::clone(&w), AllowedActions::within(COPY)));
        assert_eq!(moved(&session, 10.0), MoveOutcome::Tracking(Some(COPY)));

        let session_for_leave = Rc::clone(&session);
        *r1.on_leave.borrow_mut() = Some(Box::new(move || {
            let _ = session_for_leave.cancel();
        }));

        f.dispatch.unregister_local_payload(t1).expect("unregister");
        f.dispatch.unregister_local_payload(t2).expect("unregister");
        f.owner.tick(EventTime::from_nanos(1_000_000));
        assert_eq!(count(&f.log, "R1:left"), 1);
        assert_eq!(count(&f.log, "R2:left"), 1);
    });
}

#[test]
fn multi_window_dropped_offer_exclusion_recheck_and_duplicate_dropped() {
    // Subcase 1: Duplicate/refused Dropped on sibling window never clobbers Taken -> Failed,
    // and dropped offers are excluded from next_deadline, held_count, and tick.
    in_lane(|f| {
        let win_a = f.presentation;
        let win_b = presentation(2);
        let probe_b = Rc::new(Probe {
            spots: RefCell::new(Vec::new()),
            popup: Cell::new(None),
            busy: Cell::new(false),
        });
        let hit_b = HitTestHandle::new(f.dispatch.clone(), probe_b.clone());
        f.owner.attach_presentation(
            win_b,
            WindowId::try_from_raw(2).expect("window id"),
            hit_b.clone(),
        );

        let _spot_a = f.spring_spot(
            "A",
            0.0,
            100.0,
            Some(COPY),
            Some(SpringLoading {
                delay: Duration::ZERO,
            }),
        );
        let spot_b = Rc::new(Spot {
            name: "B",
            log: Rc::clone(&f.log),
            answer: Cell::new(Some(COPY)),
            on_enter: RefCell::new(None),
            on_leave: RefCell::new(None),
            spring: None,
            scopes: RefCell::default(),
            values: RefCell::default(),
            fetch_text: true,
            fetched: RefCell::default(),
            on_spring: RefCell::new(None),
            on_autoscroll: RefCell::new(None),
            on_drop: RefCell::new(None),
        });
        let target_b = f
            .dispatch
            .register_local_payload(Rc::new(DropReceiverSlot(spot_b.clone())))
            .expect("active lane");
        probe_b.spots.borrow_mut().push((0.0, 100.0, target_b));

        // Offer 1: hovering A (with armed spring deadline) and dropped on B (pending fetch).
        let offer1 = f.text_offer();
        let id1 = offer1.id();
        f.deliver(
            win_a,
            DragDropEvent::Entered {
                offer: offer1.clone(),
                allowed: COPY,
                position: Some(Point::new(10.0, 10.0)),
            },
        );
        assert!(f.owner.next_deadline().is_some());

        f.owner.deliver(
            win_b,
            DragDropEvent::Entered {
                offer: offer1,
                allowed: COPY,
                position: Some(Point::new(10.0, 10.0)),
            },
            &mut |pos, kind| hit_b.hit_test_at(pos, kind).ok().map(|s| s.path().to_vec()),
        );
        f.owner.deliver(
            win_b,
            DragDropEvent::Dropped {
                id: id1,
                action: COPY,
                position: Some(Point::new(10.0, 10.0)),
            },
            &mut |pos, kind| hit_b.hit_test_at(pos, kind).ok().map(|s| s.path().to_vec()),
        );
        assert_eq!(
            f.owner.next_deadline(),
            None,
            "dropped offer's sibling hover must not arm a deadline that tick skips"
        );
        // Running tick must NOT fire A:spring after offer1 dropped on B.
        f.owner.tick(EventTime::from_nanos(1_000_000));
        assert_eq!(count(&f.log, "A:spring"), 0);

        // Refusing Dropped on sibling window A while B's fetch is pending must not clobber Taken.
        f.owner.refuse(
            win_a,
            &DragDropEvent::Dropped {
                id: id1,
                action: COPY,
                position: Some(Point::new(10.0, 10.0)),
            },
        );
        let (_, _, completer) = f.source.requests.borrow_mut().remove(0);
        completer.complete(Ok(TransferPayload::Text("hello".to_owned())));
        let mut fetch = std::pin::pin!(spot_b.fetched.borrow_mut().pop().expect("B requested"));
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        assert!(matches!(
            std::future::Future::poll(fetch.as_mut(), &mut cx),
            std::task::Poll::Ready(Ok(TransferPayload::Text(ref text))) if text == "hello"
        ));
        f.owner.tick(EventTime::from_nanos(2_000_000));
        assert_eq!(*f.source.concluded.borrow(), [id1]);
        assert_eq!(
            *f.source.conclusions.borrow(),
            [DropConclusion::Taken],
            "sibling refuse(Dropped) must not clobber Taken into Failed"
        );

        // Offer 2: held on uncommitted A, then dropped on B with pending fetch -> held_count == 0.
        let offer2 = f.text_offer();
        let id2 = offer2.id();
        assert!(
            f.owner
                .hold(
                    win_a,
                    DragDropEvent::Entered {
                        offer: offer2.clone(),
                        allowed: COPY,
                        position: Some(Point::new(10.0, 10.0)),
                    },
                )
                .is_none()
        );
        assert_eq!(f.owner.held_count(win_a), 1);
        f.owner.deliver(
            win_b,
            DragDropEvent::Entered {
                offer: offer2,
                allowed: COPY,
                position: Some(Point::new(10.0, 10.0)),
            },
            &mut |pos, kind| hit_b.hit_test_at(pos, kind).ok().map(|s| s.path().to_vec()),
        );
        f.owner.deliver(
            win_b,
            DragDropEvent::Dropped {
                id: id2,
                action: COPY,
                position: Some(Point::new(10.0, 10.0)),
            },
            &mut |pos, kind| hit_b.hit_test_at(pos, kind).ok().map(|s| s.path().to_vec()),
        );
        assert_eq!(
            f.owner.held_count(win_a),
            0,
            "dropped offer must not keep held_count > 0 on sibling window A"
        );
    });

    // Subcase 2: `recheck_resting_offers` re-checks offer state when `hit` exits the offer,
    // returning `false` instead of a spurious `true`.
    in_lane(|f| {
        let _spot = f.spot("A", 0.0, 100.0, Some(COPY));
        let offer = f.text_offer();
        let id = offer.id();
        f.deliver(
            f.presentation,
            DragDropEvent::Entered {
                offer,
                allowed: COPY,
                position: Some(Point::new(10.0, 10.0)),
            },
        );
        let changed = f.owner.recheck_resting_offers(f.presentation, &mut |_, _| {
            f.owner
                .deliver(f.presentation, DragDropEvent::Exited { id }, &mut |_, _| {
                    Some(Vec::new())
                });
            Some(Vec::new())
        });
        assert!(
            !changed,
            "recheck_resting_offers must return false when hit exited the offer"
        );
    });
}

#[test]
fn drag_cursor_handles_reentrant_show_hide_panic_and_superseded_token() {
    use flui_foundation::panic::payload_text;
    use flui_interaction::drag::DragAndDrop;
    use flui_interaction::pointer::MouseTracker;
    use flui_platform::{
        Cursor, CursorIcon,
        input::pointer::{DeviceId, PointerRole},
    };

    let mouse = |id: u64| {
        PointerSource::new(
            PointerId::try_from(id).expect("nonzero pointer"),
            PointerKind::Mouse,
        )
        .with_device(DeviceId::try_from(id).expect("nonzero device"))
        .with_role(PointerRole::Primary)
    };

    // Subcase A: Reentrant `show()` inside `MouseTracker`'s cursor callback keeps the newest
    // cursor (`NoDrop`) and leaves the override live for subsequent moves.
    in_lane(|f| {
        let _copy_spot = f.spot("copy", 0.0, 50.0, Some(COPY));
        let _decline_spot = f.spot("decline", 50.0, 100.0, None);
        let tracker = MouseTracker::new();
        let published: Rc<RefCell<Vec<Cursor>>> = Rc::new(RefCell::new(Vec::new()));
        let session_slot: Rc<RefCell<Option<DragSession>>> = Rc::new(RefCell::new(None));

        let published_cb = Rc::clone(&published);
        let session_cb = Rc::clone(&session_slot);
        let reentered = Cell::new(false);
        tracker.set_cursor_change_callback(Rc::new(move |_src, cursor| {
            published_cb.borrow_mut().push(cursor.clone());
            if *cursor == Cursor::Icon(CursorIcon::Copy) && !reentered.replace(true) {
                let active = session_cb.borrow();
                if let Some(session) = active.as_ref() {
                    let _ = session.pointer_moved(Offset::new(75.0, 10.0), None);
                }
            }
        }));

        let win = window(None);
        let dnd = DragAndDrop::new(
            f.handle.clone(),
            f.presentation,
            Rc::downgrade(&win),
            &tracker,
        );
        let start = dnd
            .drag(
                vec![DragItem::new().with_value("item".to_owned())],
                AllowedActions::within(COPY),
            )
            .pointer(mouse(1))
            .hit_test(f.hit.clone());
        let session = dnd.start(start).expect("start drag");
        *session_slot.borrow_mut() = Some(session);

        {
            let active = session_slot.borrow();
            let _ = active
                .as_ref()
                .expect("session")
                .pointer_moved(Offset::new(25.0, 10.0), None);
        }
        assert_eq!(
            published.borrow().last().cloned(),
            Some(Cursor::Icon(CursorIcon::NoDrop)),
            "outer show() must not drop the inner override and reset cursor to Default"
        );
        {
            let active = session_slot.borrow();
            let _ = active
                .as_ref()
                .expect("session")
                .pointer_moved(Offset::new(25.0, 10.0), None);
        }
        assert_eq!(
            published.borrow().last().cloned(),
            Some(Cursor::Icon(CursorIcon::Copy)),
            "DragCursor must remain live after reentrant show()"
        );
        drop(session_slot.borrow_mut().take());
    });

    // Subcase B: Reentrant `hide()` via OS escalation inside `cursor_change_callback`
    // eagerly releases the override *during* `hide()` (before outer `show()` returns).
    in_lane(|f| {
        let _copy_spot = f.spot("copy", 0.0, 50.0, Some(COPY));
        let tracker = MouseTracker::new();
        let published: Rc<RefCell<Vec<Cursor>>> = Rc::new(RefCell::new(Vec::new()));
        let session_slot: Rc<RefCell<Option<DragSession>>> = Rc::new(RefCell::new(None));
        let cleared_inside_hide = Rc::new(Cell::new(false));

        let published_cb = Rc::clone(&published);
        let session_cb = Rc::clone(&session_slot);
        let cleared_cb = Rc::clone(&cleared_inside_hide);
        let escalated = Cell::new(false);
        tracker.set_cursor_change_callback(Rc::new(move |_src, cursor| {
            published_cb.borrow_mut().push(cursor.clone());
            if *cursor == Cursor::Icon(CursorIcon::Copy) && !escalated.replace(true) {
                let active = session_cb.borrow();
                if let Some(session) = active.as_ref() {
                    let _ = session.pointer_moved(Offset::new(150.0, 10.0), None);
                    // Pin eager `shown.release()` inside `hide()` before outer `show()` returns.
                    cleared_cb.set(
                        published_cb.borrow().last() == Some(&Cursor::Icon(CursorIcon::Default)),
                    );
                }
            }
        }));

        let win = window(Some(OsDragStart::OnLeavingWindow));
        let dnd = DragAndDrop::new(
            f.handle.clone(),
            f.presentation,
            Rc::downgrade(&win),
            &tracker,
        );
        let start = dnd
            .drag(
                vec![
                    DragItem::new()
                        .with_value("item".to_owned())
                        .with_text("item"),
                ],
                AllowedActions::new(COPY, COPY),
            )
            .reach(DragReach::System)
            .pointer(mouse(1))
            .hit_test(f.hit.clone());
        let session = dnd.start(start).expect("start drag");
        *session_slot.borrow_mut() = Some(session);

        {
            let active = session_slot.borrow();
            let _ = active
                .as_ref()
                .expect("session")
                .pointer_moved(Offset::new(25.0, 10.0), None);
        }
        assert!(
            cleared_inside_hide.get(),
            "hide() must eagerly release CursorOverride before outer show() returns"
        );
        let count_before_drop = published.borrow().len();
        drop(session_slot.borrow_mut().take());
        assert_eq!(
            published.borrow().len(),
            count_before_drop,
            "override must already have been cleared before session drop"
        );
    });

    // Subcase C: Panic in `shown.set(cursor)` keeps the active override alive until drop.
    in_lane(|f| {
        let _copy_spot = f.spot("copy", 0.0, 50.0, Some(COPY));
        let _decline_spot = f.spot("decline", 50.0, 100.0, None);
        let tracker = MouseTracker::new();
        let panic_on_copy = Rc::new(Cell::new(true));
        let panic_cb = Rc::clone(&panic_on_copy);
        let published: Rc<RefCell<Vec<Cursor>>> = Rc::new(RefCell::new(Vec::new()));
        let published_cb = Rc::clone(&published);
        tracker.set_cursor_change_callback(Rc::new(move |_src, cursor| {
            published_cb.borrow_mut().push(cursor.clone());
            if *cursor == Cursor::Icon(CursorIcon::Copy) {
                assert!(!panic_cb.replace(false), "cursor-callback-panic");
            }
        }));

        let win = window(None);
        let dnd = DragAndDrop::new(
            f.handle.clone(),
            f.presentation,
            Rc::downgrade(&win),
            &tracker,
        );
        let start = dnd
            .drag(
                vec![DragItem::new().with_value("item".to_owned())],
                AllowedActions::within(COPY),
            )
            .pointer(mouse(1))
            .hit_test(f.hit.clone());
        let session = dnd.start(start).expect("start drag");
        let _ = session.pointer_moved(Offset::new(75.0, 10.0), None);

        let failed = catch_unwind(AssertUnwindSafe(|| {
            let _ = session.pointer_moved(Offset::new(25.0, 10.0), None);
        }));
        assert_eq!(
            payload_text(failed.expect_err("cursor panic must unwind").as_ref()),
            Some("cursor-callback-panic")
        );
        drop(session);
        assert_eq!(
            published.borrow().last().cloned(),
            Some(Cursor::Icon(CursorIcon::Default)),
            "override must stay alive across cursor callback panic until session ends"
        );
    });

    // Subcase D: Reentrant `hide()` (via `detach_presentation`) inside initial
    // `override_cursor` during `dnd.start()` when `self.shown` is still `None`:
    // epoch mismatch must release the stale `created` override instead of storing it.
    in_lane(|f| {
        let tracker = MouseTracker::new();
        let published: Rc<RefCell<Vec<Cursor>>> = Rc::new(RefCell::new(Vec::new()));
        let published_cb = Rc::clone(&published);
        let owner_cb = Rc::clone(&f.owner);
        let pres = f.presentation;
        let detached = Cell::new(false);
        tracker.set_cursor_change_callback(Rc::new(move |_src, cursor| {
            published_cb.borrow_mut().push(cursor.clone());
            if *cursor == Cursor::Icon(CursorIcon::Grabbing) && !detached.replace(true) {
                owner_cb.detach_presentation(pres);
            }
        }));

        let win = window(None);
        let dnd = DragAndDrop::new(
            f.handle.clone(),
            f.presentation,
            Rc::downgrade(&win),
            &tracker,
        );
        let start = dnd
            .drag(
                vec![DragItem::new().with_value("item".to_owned())],
                AllowedActions::within(COPY),
            )
            .pointer(mouse(1))
            .hit_test(f.hit.clone());
        let session = dnd.start(start).expect("start drag");
        assert_eq!(
            published.borrow().last().cloned(),
            Some(Cursor::Icon(CursorIcon::Default)),
            "stale override created before reentrant hide() must be released on return"
        );
        drop(session);
    });

    // Subcase E: Concurrent drag `S2` supersedes `S1`'s `CursorOverride` token and ends;
    // `S1`'s next `show(Copy)` re-acquires an active override instead of silently no-oping.
    in_lane(|f| {
        let _copy_spot = f.spot("copy", 0.0, 50.0, Some(COPY));
        let tracker = MouseTracker::new();
        let published: Rc<RefCell<Vec<Cursor>>> = Rc::new(RefCell::new(Vec::new()));
        let published_cb = Rc::clone(&published);
        tracker.set_cursor_change_callback(Rc::new(move |_src, cursor| {
            published_cb.borrow_mut().push(cursor.clone());
        }));

        let win = window(None);
        let dnd = DragAndDrop::new(
            f.handle.clone(),
            f.presentation,
            Rc::downgrade(&win),
            &tracker,
        );
        let s1 = dnd
            .start(
                dnd.drag(
                    vec![DragItem::new().with_value("s1".to_owned())],
                    AllowedActions::within(COPY),
                )
                .pointer(mouse(1))
                .hit_test(f.hit.clone()),
            )
            .expect("start s1");
        let s2 = dnd
            .start(
                dnd.drag(
                    vec![DragItem::new().with_value("s2".to_owned())],
                    AllowedActions::within(COPY),
                )
                .pointer(mouse(2))
                .hit_test(f.hit.clone()),
            )
            .expect("start s2");
        drop(s2);
        assert_eq!(
            published.borrow().last().cloned(),
            Some(Cursor::Icon(CursorIcon::Default))
        );

        let _ = s1.pointer_moved(Offset::new(25.0, 10.0), None);
        assert_eq!(
            published.borrow().last().cloned(),
            Some(Cursor::Icon(CursorIcon::Copy)),
            "S1 must re-acquire a fresh CursorOverride after S2 superseded and released its token"
        );
        drop(s1);
    });
}

#[test]
fn drag_owner_post_drop_quiescence_stop_coverage_and_hit_metadata_containment() {
    use flui_foundation::panic::payload_text;

    struct PanickingMeta {
        message: &'static str,
        drops: Rc<Cell<u32>>,
    }

    impl Drop for PanickingMeta {
        fn drop(&mut self) {
            self.drops.set(self.drops.get() + 1);
            panic!("{}", self.message);
        }
    }

    // Subcase A: Multi-window OS drag dropped on B (with pending fetch) makes sibling A
    // report 0 resting offers, skip `recheck_resting_offers`, skip `deliver(Moved)`, and
    // leave `incoming.os_allowed` unchanged (observed on `drag_left` during `Exited`).
    in_lane(|f| {
        struct LeaveActionSpot {
            allowed_on_leave: Rc<Cell<Option<TransferActions>>>,
            log: Log,
            fetches: RefCell<Vec<DragFetch>>,
        }
        impl DropReceiver for LeaveActionSpot {
            fn drag_entered(&self, drag: &DragView<'_>, _at: DragPoint) -> DropFeedback {
                self.log.borrow_mut().push("LA:enter".to_owned());
                if let Some(fetch) = drag.request(&TransferFormat::Text, TransferLimits::default())
                {
                    self.fetches.borrow_mut().push(fetch);
                }
                DropFeedback { accept: Some(COPY) }
            }
            fn drag_moved(&self, _drag: &DragView<'_>, _at: DragPoint) -> DropFeedback {
                self.log.borrow_mut().push("LA:move".to_owned());
                DropFeedback { accept: Some(COPY) }
            }
            fn drag_left(&self, drag: &DragView<'_>) {
                self.allowed_on_leave.set(Some(drag.allowed()));
                self.log.borrow_mut().push("LA:left".to_owned());
            }
            fn dropped(&self, _drag: &DragView<'_>, _at: DragPoint, _action: TransferActions) {}
        }

        let allowed_on_leave = Rc::new(Cell::new(None));
        let spot_a = Rc::new(LeaveActionSpot {
            allowed_on_leave: Rc::clone(&allowed_on_leave),
            log: Rc::clone(&f.log),
            fetches: RefCell::new(Vec::new()),
        });
        let target_a = f
            .dispatch
            .register_local_payload(Rc::new(DropReceiverSlot(spot_a)))
            .expect("active lane");
        f.probe.spots.borrow_mut().push((0.0, 50.0, target_a));

        let spot_b = f.unregistered("B", Some(COPY), None);
        f.register(&spot_b, 50.0, 100.0);

        let (pres_b, offer) = two_windows(f);
        let id = offer.id();
        entered(f, pres_b, &offer, 75.0);
        // Complete A's enter fetch, keep a pending request on B's drop.
        let (_, _, enter_completer) = f.source.requests.borrow_mut().pop().expect("enter fetch");
        enter_completer.complete(Ok(TransferPayload::Text("hello".into())));
        // Register a fresh fetch on B entry so B's drop stays pending.
        let mut spot_b2 = f.unregistered("B2", Some(COPY), None);
        Rc::get_mut(&mut spot_b2).expect("sole").fetch_text = true;
        f.register(&spot_b2, 50.0, 100.0);
        f.deliver(
            pres_b,
            DragDropEvent::Moved {
                id,
                allowed: COPY,
                position: Point::new(75.0, 10.0),
            },
        );
        f.deliver(
            pres_b,
            DragDropEvent::Dropped {
                id,
                action: COPY,
                position: Some(Point::new(75.0, 10.0)),
            },
        );
        assert!(f.source.concluded.borrow().is_empty());

        let log_before = f.log.borrow().len();
        assert_eq!(f.owner.resting_offer_count(f.presentation), 0);
        assert!(
            !f.owner
                .recheck_resting_offers(f.presentation, &mut |_, _| Some(Vec::new()))
        );
        f.deliver(
            f.presentation,
            DragDropEvent::Moved {
                id,
                allowed: MOVE,
                position: Point::new(10.0, 10.0),
            },
        );
        assert_eq!(
            f.log.borrow().len(),
            log_before,
            "sibling presentation must run no hover callbacks after offer dropped on B"
        );
        // Exit A's hover and verify `drag.allowed_actions()` stayed `COPY` (not overwritten to `MOVE`).
        f.deliver(f.presentation, DragDropEvent::Exited { id });
        assert_eq!(
            allowed_on_leave.get(),
            Some(COPY),
            "post-drop Moved on sibling must not overwrite incoming.os_allowed"
        );
    });

    // Subcase B: Mid-`hit` drop on sibling `pres_b` inside `recheck_resting_offers`
    // (pinning `still_resting`) and inside `deliver(Moved)` (pinning post-`hit` `has_dropped`).
    for via_recheck in [true, false] {
        in_lane(|f| {
            let _spot_a = f.spot("A", 0.0, 50.0, Some(COPY));
            let mut spot_b = f.unregistered("B", Some(COPY), None);
            Rc::get_mut(&mut spot_b).expect("sole").fetch_text = true;
            f.register(&spot_b, 50.0, 100.0);

            let (pres_b, offer) = two_windows(f);
            let id = offer.id();
            entered(f, pres_b, &offer, 75.0);
            let log_before = f.log.borrow().len();
            let feedback_before = f.source.feedback.borrow().len();

            let owner_cb = Rc::clone(&f.owner);
            let mut hit_that_drops = |_: Offset<f64>, _: PointerKind| {
                owner_cb.deliver(
                    pres_b,
                    DragDropEvent::Dropped {
                        id,
                        action: COPY,
                        position: None,
                    },
                    &mut |_, _| Some(Vec::new()),
                );
                Some(Vec::new())
            };

            if via_recheck {
                let changed = f
                    .owner
                    .recheck_resting_offers(f.presentation, &mut hit_that_drops);
                assert!(
                    !changed,
                    "still_resting must abort recheck once hit dropped offer on sibling B"
                );
            } else {
                f.owner.deliver(
                    f.presentation,
                    DragDropEvent::Moved {
                        id,
                        allowed: COPY,
                        position: Point::new(15.0, 10.0),
                    },
                    &mut hit_that_drops,
                );
            }
            assert_eq!(
                count(&f.log, "A:left"),
                0,
                "via_recheck={via_recheck}: A must not run hover callbacks after mid-hit drop on B"
            );
            assert_eq!(
                f.source.feedback.borrow().len(),
                feedback_before,
                "via_recheck={via_recheck}: no OS feedback after mid-hit drop"
            );
            assert!(f.log.borrow().len() > log_before, "B received drop");
        });
    }

    // Subcase C: `retire_path` in `recheck_resting_offers` and `update_incoming`, plus
    // `failure.retire(snapshot)` in `move_session`, contain two panicking `HitMetadata` drops.
    for path_kind in [0_u8, 1, 2] {
        in_lane(|f| {
            let drops = Rc::new(Cell::new(0_u32));
            let drops_check = Rc::clone(&drops);
            let make_panicking_entries = |drops: &Rc<Cell<u32>>| {
                vec![
                    HitTestEntry::new(RenderId::new(1)).metadata(HitMetadata::new(PanickingMeta {
                        message: "first-drag-meta",
                        drops: Rc::clone(drops),
                    })),
                    HitTestEntry::new(RenderId::new(2)).metadata(HitMetadata::new(PanickingMeta {
                        message: "second-drag-meta",
                        drops: Rc::clone(drops),
                    })),
                ]
            };

            let outcome = match path_kind {
                0 => {
                    let offer = f.text_offer();
                    f.deliver(
                        f.presentation,
                        DragDropEvent::Entered {
                            offer,
                            allowed: COPY,
                            position: Some(Point::new(10.0, 10.0)),
                        },
                    );
                    catch_unwind(AssertUnwindSafe(|| {
                        let _ = f.owner.recheck_resting_offers(f.presentation, &mut |_, _| {
                            Some(make_panicking_entries(&drops))
                        });
                    }))
                }
                1 => {
                    let offer = f.text_offer();
                    let id = offer.id();
                    f.deliver(
                        f.presentation,
                        DragDropEvent::Entered {
                            offer,
                            allowed: COPY,
                            position: Some(Point::new(10.0, 10.0)),
                        },
                    );
                    catch_unwind(AssertUnwindSafe(|| {
                        f.owner.deliver(
                            f.presentation,
                            DragDropEvent::Moved {
                                id,
                                allowed: COPY,
                                position: Point::new(20.0, 10.0),
                            },
                            &mut |_, _| Some(make_panicking_entries(&drops)),
                        );
                    }))
                }
                _ => {
                    struct MetaScene(Rc<Cell<u32>>);
                    impl HitTestProbe for MetaScene {
                        fn probe(
                            &self,
                            _position: Offset<f64>,
                            _kind: PointerKind,
                            result: &mut HitTestResult,
                        ) -> Result<(), InteractionDispatchError> {
                            result.add(HitTestEntry::new(RenderId::new(1)).metadata(
                                HitMetadata::new(PanickingMeta {
                                    message: "first-drag-meta",
                                    drops: Rc::clone(&self.0),
                                }),
                            ));
                            result.add(HitTestEntry::new(RenderId::new(2)).metadata(
                                HitMetadata::new(PanickingMeta {
                                    message: "second-drag-meta",
                                    drops: Rc::clone(&self.0),
                                }),
                            ));
                            Ok(())
                        }
                    }
                    let meta_hit =
                        HitTestHandle::new(f.dispatch.clone(), Rc::new(MetaScene(drops)));
                    let session = f
                        .handle
                        .start(
                            DragStart::new(
                                f.presentation,
                                vec![DragItem::new().with_value("x".to_owned())],
                                AllowedActions::within(COPY),
                            )
                            .hit_test(meta_hit)
                            .observer(Rc::new(Observer(Rc::clone(&f.log)))),
                        )
                        .expect("start");
                    let res = catch_unwind(AssertUnwindSafe(|| {
                        let _ = session.pointer_moved(Offset::new(10.0, 10.0), None);
                    }));
                    assert_eq!(
                        count(&f.log, "observer:moved"),
                        1,
                        "move_session must contain snapshot drop panic and still notify observer.moved"
                    );
                    res
                }
            };
            let err = outcome.expect_err("first metadata panic must propagate without aborting");
            assert_eq!(payload_text(err.as_ref()), Some("first-drag-meta"));
            assert_eq!(
                drops_check.get(),
                2,
                "path_kind={path_kind}: both HitMetadata destructors must run under containment"
            );
        });
    }

    // Subcase D: `DragOwner::stop()` cancels unattached sessions and incoming offers, refuses
    // reentrant starts during `stop()` without looping, and still detaches sibling presentations
    // even when an earlier presentation's callback panics.
    in_lane(|f| {
        let pres_a = presentation(10);
        let pres_b = presentation(20);
        // Deliberately do NOT attach `pres_a` or `pres_b`.
        let spot_a = f.spot("UA", 0.0, 50.0, Some(COPY));
        let spot_b = f.spot("UB", 50.0, 100.0, Some(COPY));

        let handle_cb = f.handle.clone();
        let owner_cb = Rc::clone(&f.owner);
        let hit_cb = f.hit.clone();
        let reentrant_refused = Rc::new(Cell::new(false));
        let reentrant_refused_cb = Rc::clone(&reentrant_refused);
        let late_offer = f.text_offer();
        *spot_a.on_leave.borrow_mut() = Some(Box::new(move || {
            let err = handle_cb
                .start(
                    DragStart::new(
                        pres_a,
                        vec![DragItem::new().with_value("re".to_owned())],
                        AllowedActions::within(COPY),
                    )
                    .hit_test(hit_cb.clone()),
                )
                .expect_err("stop() must refuse reentrant DragHandle::start");
            assert_eq!(err, DragError::SessionClosed);
            // Also verify `attach_presentation` and `admit_offer` ignore admissions once stopped.
            owner_cb.attach_presentation(
                pres_a,
                WindowId::try_from_raw(10).expect("win 10"),
                hit_cb.clone(),
            );
            owner_cb.deliver(
                pres_a,
                DragDropEvent::Entered {
                    offer: late_offer.clone(),
                    allowed: COPY,
                    position: Some(Point::new(25.0, 10.0)),
                },
                &mut |pos, kind| {
                    hit_cb
                        .hit_test_at(pos, kind)
                        .ok()
                        .map(|s| s.path().to_vec())
                },
            );
            reentrant_refused_cb.set(true);
            panic!("stop-leave-panic");
        }));

        let session = f
            .handle
            .start(
                DragStart::new(
                    pres_a,
                    vec![DragItem::new().with_value("x".to_owned())],
                    AllowedActions::within(COPY),
                )
                .hit_test(f.hit.clone())
                .observer(Rc::new(Observer(Rc::clone(&f.log)))),
            )
            .expect("start unattached drag");
        let _ = session.pointer_moved(Offset::new(25.0, 10.0), None);

        let offer = f.text_offer();
        f.deliver(
            pres_b,
            DragDropEvent::Entered {
                offer,
                allowed: COPY,
                position: Some(Point::new(75.0, 10.0)),
            },
        );

        let outcome = catch_unwind(AssertUnwindSafe(|| f.owner.stop()));
        let err = outcome.expect_err("first callback panic during stop() must propagate");
        assert_eq!(payload_text(err.as_ref()), Some("stop-leave-panic"));
        assert!(reentrant_refused.get());
        assert_eq!(
            count(&f.log, "UA:enter"),
            1,
            "stop() must refuse reentrant DragDropEvent::Entered admissions"
        );
        assert_eq!(f.owner.resting_offer_count(pres_a), 0);
        assert_eq!(
            count(&f.log, "UA:left"),
            1,
            "stop() must cancel live session on unattached presentation"
        );
        assert_eq!(
            count(&f.log, "observer:ended Cancelled"),
            1,
            "stop() must notify observer with Cancelled"
        );
        assert_eq!(
            count(&f.log, "UB:left"),
            1,
            "stop() must still exit incoming offer on unattached sibling presentation after panic"
        );
        let _ = spot_b;
        drop(session);
    });
}

// --- the platform lifts a press (ADR-0586) -------------------------------------------------------

/// A window whose system recognises the drag gesture itself.
fn lifting() -> Rc<dyn PlatformWindow> {
    window(Some(OsDragStart::AtLift))
}

fn fresh_press() -> PressId {
    IdMint::<PressId>::new().next().expect("a fresh mint")
}

/// Ask for the drag of `press`, as a host does from the platform's gesture.
fn lift(f: &Fixture, press: PressId) -> Option<OsDragParts> {
    let gestures = GestureBinding::with_clock(Rc::new(ManualClock::new()));
    f.owner
        .lift(f.presentation, press, &gestures)
        .map(OsDragRequest::into_parts)
}

/// A drag that runs in its window leaves with the platform's lift of its press: its targets and
/// its source hear so at once, and hear that the item left only as the platform carries it away.
/// The moves that still come are not its own, and it ends as the platform says.
///
/// Red-check: tell the source that the item left as the lift is answered.
/// ```diff
/// src/drag/lift.rs
/// -        failure.invoke(|| observer.lifted());
/// +        failure.invoke(|| { observer.lifted(); observer.left() });
/// ```
#[test]
fn a_lift_takes_the_running_drag_of_its_press() {
    for carried in [true, false] {
        in_lane(|f| {
            let _a = f.spot("A", 0.0, 50.0, Some(COPY));
            let press = fresh_press();
            let session = f.start_pressed(
                lifting(),
                AllowedActions::new(COPY, COPY),
                None,
                vec![DragItem::new().with_text("x")],
                Some(press),
            );
            moved(&session, 10.0);
            let mut parts = lift(f, press).expect("the drag leaves");
            assert_eq!(parts.press, Some(press));
            assert_eq!(session.stage(), Ok(DragStage::System));
            assert_eq!(moved(&session, 20.0), MoveOutcome::OsOwned);
            let begin = parts.on_begin.take().expect("a lift is told it began");
            if carried {
                begin();
            }
            assert!(lift(f, press).is_none(), "lifted once");
            (parts.on_end)(OsDragEnd::Cancelled);
            let mut expected = vec!["A:enter", "observer:moved", "A:left", "observer:lifted"];
            expected.extend(carried.then_some("observer:left"));
            expected.push("observer:ended Cancelled");
            assert_eq!(logged(&f.log), expected);
        });
    }
}

/// A hook the platform runs late, once the session is over, tells the source nothing more.
#[test]
fn an_item_that_leaves_after_its_drag_ended_is_not_reported() {
    in_lane(|f| {
        let press = fresh_press();
        let _session = f.start_pressed(
            lifting(),
            AllowedActions::new(COPY, COPY),
            None,
            vec![DragItem::new().with_text("x")],
            Some(press),
        );
        let mut parts = lift(f, press).expect("the drag leaves");
        let begin = parts.on_begin.take().expect("a lift is told it began");
        (parts.on_end)(OsDragEnd::Cancelled);
        begin();
        assert_eq!(
            logged(&f.log),
            ["observer:lifted", "observer:ended Cancelled"]
        );
    });
}

/// A lift with no drag of its press to give changes nothing: the drag of another press, of
/// another window, and one that stays in the application go on in their window.
#[test]
fn a_lift_leaves_a_drag_that_is_not_its_own_in_the_window() {
    let within = AllowedActions::within(COPY);
    let outside = AllowedActions::new(COPY, COPY);
    for (name, allowed, own_press, own_window) in [
        ("another press", outside, false, true),
        ("another window", outside, true, false),
        ("inside the application", within, true, true),
    ] {
        in_lane(|f| {
            let mint = IdMint::<PressId>::new();
            let [press, other] = [(); 2].map(|()| mint.next().expect("a fresh mint"));
            let session = f.start_pressed(
                lifting(),
                allowed,
                None,
                vec![DragItem::new().with_text("x")],
                Some(press),
            );
            let gestures = GestureBinding::with_clock(Rc::new(ManualClock::new()));
            let asked = f.owner.lift(
                if own_window {
                    f.presentation
                } else {
                    presentation(2)
                },
                if own_press { press } else { other },
                &gestures,
            );
            assert!(asked.is_none(), "{name}");
            assert_eq!(session.stage(), Ok(DragStage::Armed), "{name}");
            assert_eq!(logged(&f.log), Vec::<String>::new(), "{name}");
        });
    }
}

/// A source that panics as its drag is lifted ends the drag cancelled, with the panic told to the
/// host, and the next press is lifted.
///
/// Red-check: answer the request after the panic.
/// ```diff
/// src/drag/lift.rs
/// -        failure.invoke(|| observer.lifted());
/// +        drop(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| observer.lifted())));
/// ```
#[test]
fn a_source_that_panics_at_the_lift_ends_its_drag() {
    struct Panics(Log);
    impl DragObserver for Panics {
        fn lifted(&self) {
            panic!("the source panics");
        }
        fn ended(&self, outcome: DragOutcome) {
            self.0.borrow_mut().push(format!("ended {outcome:?}"));
        }
    }
    in_lane(|f| {
        let mint = IdMint::<PressId>::new();
        let [press, next] = [(); 2].map(|()| mint.next().expect("a fresh mint"));
        let window = lifting();
        let item = || vec![DragItem::new().with_text("x")];
        let start = DragStart::new(f.presentation, item(), AllowedActions::new(COPY, COPY))
            .window(Rc::downgrade(&window))
            .press(press)
            .observer(Rc::new(Panics(Rc::clone(&f.log))));
        let session = f.handle.start(start).expect("a valid drag starts");
        let caught = catch_unwind(AssertUnwindSafe(|| lift(f, press).is_some()));
        assert_eq!(
            caught.expect_err("resumed").downcast_ref::<&str>(),
            Some(&"the source panics")
        );
        assert_eq!(logged(&f.log), ["ended Cancelled"]);
        assert_eq!(session.stage(), Ok(DragStage::Concluded));
        let _next = f.start_pressed(
            window,
            AllowedActions::new(COPY, COPY),
            None,
            item(),
            Some(next),
        );
        assert!(lift(f, next).is_some());
    });
}

/// The start the arena makes panics once its drag is ready for the platform: the platform is
/// given nothing, the drag ends cancelled, and the next press is lifted.
///
/// Red-check: answer the request though the arena panicked.
/// ```diff
/// src/drag/lift.rs
/// -        let _ = first.contain(|| gestures.lift(press));
/// +        drop(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| gestures.lift(press))));
/// ```
#[test]
fn a_start_that_panics_in_the_arena_ends_its_drag() {
    in_lane(|f| {
        let window = lifting();
        let mint = IdMint::<PressId>::new();
        let [press, next] = [(); 2].map(|()| mint.next().expect("a fresh mint"));
        let of = {
            let (window, log, at) = (Rc::clone(&window), Rc::clone(&f.log), f.presentation);
            move |press| {
                let item = vec![DragItem::new().with_text("x")];
                DragStart::new(at, item, AllowedActions::new(COPY, COPY))
                    .window(Rc::downgrade(&window))
                    .press(press)
                    .observer(Rc::new(Observer(Rc::clone(&log))))
            }
        };
        let gestures = GestureBinding::with_clock(Rc::new(ManualClock::new()));
        let (handle, start) = (f.handle.clone(), of.clone());
        let drag =
            MultiDragGestureRecognizer::builder(gestures.arena().clone(), MultiDragAxis::Free)
                .on_lift(move |_, _| {
                    let ready = handle.prepare(start(press)).expect("a valid drag");
                    let ready = ready.expect("it leaves its window");
                    Some(Box::new(move || {
                        let _session = ready.start().expect("asked for");
                        panic!("the start panics")
                    }))
                })
                .build();
        // Beside a tap the drag has not won the press yet.
        let tap = TapGestureRecognizer::builder(gestures.arena().clone())
            .on_tap(|_| ())
            .build();
        gestures
            .pointer_router()
            .add_global_handler(Rc::new(move |event| {
                drag.add_pointer(PointerDispatch::at_root(event));
                tap.add_pointer(PointerDispatch::at_root(event));
            }));
        let contact = PointerId::try_from(1).expect("nonzero");
        let down = make_down_event_for_id(contact, Offset::new(10.0, 10.0), PointerKind::Touch);
        let PointerEvent::Down(down) = down.expect("finite") else {
            panic!("a down event is one");
        };
        let down = PointerEvent::Down(down.with_press(press));
        gestures.handle_pointer_event(&down, |_| HitTestResult::new());

        let caught = catch_unwind(AssertUnwindSafe(|| {
            f.owner.lift(f.presentation, press, &gestures).is_some()
        }));
        assert_eq!(
            caught.expect_err("resumed").downcast_ref::<&str>(),
            Some(&"the start panics")
        );
        assert_eq!(logged(&f.log), ["observer:ended Cancelled"]);
        let _next = f.handle.start(of(next)).expect("a valid drag starts");
        assert!(lift(f, next).is_some());
    });
}

/// A drag made ready leaves no trace until a platform that asks for it starts it: nobody asks
/// here, so it neither starts nor tells its source.
#[test]
fn a_prepared_drag_starts_only_for_a_platform_that_asks() {
    in_lane(|f| {
        let window = lifting();
        let start = |allowed| {
            DragStart::new(
                f.presentation,
                vec![DragItem::new().with_text("x")],
                allowed,
            )
            .window(Rc::downgrade(&window))
            .observer(Rc::new(Observer(Rc::clone(&f.log))))
        };
        let stays = f.handle.prepare(start(AllowedActions::within(COPY)));
        assert!(stays.expect("a valid drag").is_none(), "it stays inside");
        let ready = f.handle.prepare(start(AllowedActions::new(COPY, COPY)));
        let ready = ready.expect("a valid drag").expect("it leaves");
        assert_eq!(ready.start().err(), Some(DragError::SessionClosed));
        assert_eq!(logged(&f.log), Vec::<String>::new());
        assert!(f.owner.take_pending_os_drags().is_empty());
    });
}

#[test]
fn escalated_drag_exiting_one_window_preserves_serialized_payload_for_other_windows() {
    in_lane(|f| {
        let pres_a = f.presentation;
        let pres_b = PresentationId::new_gen(9, flui_foundation::generation::Generation::FIRST);
        let win_b = WindowId::try_from_raw(9).expect("win 9");
        f.owner.attach_presentation(pres_b, win_b, f.hit.clone());

        let _spot_a = f.spot("A", 0.0, 50.0, Some(COPY));
        let spot_b = f.spot("B", 50.0, 100.0, Some(COPY));
        let session = f.start_with(
            desktop(),
            AllowedActions::new(COPY, COPY),
            None,
            vec![DragItem::new().with_text("live serialized payload")],
        );

        assert_eq!(moved(&session, -10.0), MoveOutcome::Escalating);
        let mut os = enter_one(f);
        let offer = f.offer_for(&os);
        let offer_id = offer.id();

        // Enter then exit window A: retiring window A's `Incoming` must not wipe
        // the shared `SessionData`'s serialized slots.
        f.deliver(
            pres_a,
            DragDropEvent::Entered {
                offer: offer.clone(),
                allowed: COPY,
                position: Some(Point::new(25.0, 10.0)),
            },
        );
        f.deliver(pres_a, DragDropEvent::Exited { id: offer_id });

        // The OS session's provider (sharing `Rc<SessionData>`) must still read the payload.
        let payload = (os.provider)(RepresentationIndex(0))
            .expect("exiting one window must not wipe serialized payload of a live shared drag");
        assert!(
            matches!(payload, TransferPayload::Text(ref text) if text == "live serialized payload"),
            "unexpected payload: {payload:?}"
        );

        // Entering and dropping on window B must still succeed against the live session.
        f.deliver(
            pres_b,
            DragDropEvent::Entered {
                offer,
                allowed: COPY,
                position: Some(Point::new(75.0, 10.0)),
            },
        );
        f.deliver(
            pres_b,
            DragDropEvent::Dropped {
                id: offer_id,
                action: COPY,
                position: Some(Point::new(75.0, 10.0)),
            },
        );
        assert_eq!(count(&f.log, "B:dropped COPY"), 1);
        let _ = (spot_b, session);
    });
}
