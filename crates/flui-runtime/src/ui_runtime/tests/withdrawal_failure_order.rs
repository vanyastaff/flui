//! A frame's first failure is the one that resumes. Telling the OS that a drag's receiver is
//! gone comes right after the build, so its failure outranks what the sink or a subscriber
//! raises later in the same frame (ADR-0211 §16).

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;

use flui_foundation::DataTransferId;
use flui_foundation::generation::Generation;
use flui_foundation::geometry::Point;
use flui_interaction::drag::{DragPoint, DragView, DropReceiver, DropReceiverSlot};
use flui_interaction::pointer::{HitMetadata, HitTestEntry, HitTestResult};
use flui_platform::DragDropEvent;
use flui_platform::transfer::data::{
    DataTransferOffer, DragTransport, DropConclusion, DropFeedback, RepresentationIndex,
    TransferActions, TransferError, TransferFormat, TransferLimits, TransferRequest,
};

use super::tracing_probes::with_subscriber;
use super::*;

/// An OS drag source whose next feedback panics once armed.
struct FeedbackFailsWhenArmed(AtomicBool);

impl DragTransport for FeedbackFailsWhenArmed {
    fn request(
        &self,
        id: DataTransferId,
        _representation: RepresentationIndex,
        _limits: TransferLimits,
    ) -> TransferRequest {
        TransferRequest::ready(Err(TransferError::StaleOffer(id)))
    }

    fn update_drop_feedback(&self, _id: DataTransferId, _feedback: DropFeedback) {
        assert!(!self.0.swap(false, Ordering::SeqCst), "withdrawal failure");
    }

    fn conclude_drop(&self, _id: DataTransferId, _conclusion: DropConclusion) {}
}

struct AcceptsCopy;

impl DropReceiver for AcceptsCopy {
    fn drag_entered(&self, _drag: &DragView<'_>, _at: DragPoint) -> DropFeedback {
        DropFeedback {
            accept: Some(TransferActions::COPY),
        }
    }
    fn drag_moved(&self, _drag: &DragView<'_>, _at: DragPoint) -> DropFeedback {
        DropFeedback {
            accept: Some(TransferActions::COPY),
        }
    }
    fn drag_left(&self, _drag: &DragView<'_>) {}
    fn dropped(&self, _drag: &DragView<'_>, _at: DragPoint, _action: TransferActions) {}
}

/// Which later step of the frame fails after the withdrawal did.
#[derive(Clone, Copy)]
enum LaterFailure {
    /// A subscriber panics as the sink's span opens: the scene is lost.
    SubmitSpanOpens,
    /// A subscriber panics as the sink's span exits, after the sink answered.
    SubmitSpanExits,
}

struct PanicsAtSubmit {
    failure: LaterFailure,
    submit: flui_foundation::sync::CrossThreadMutex<Option<u64>>,
    next: std::sync::atomic::AtomicU64,
}

impl tracing::Subscriber for PanicsAtSubmit {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, attributes: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        let id = self.next.fetch_add(1, Ordering::SeqCst) + 1;
        if attributes.metadata().target() == "flui.frame"
            && attributes.metadata().name() == "submit"
        {
            assert!(
                !matches!(self.failure, LaterFailure::SubmitSpanOpens),
                "submit probe"
            );
            *self.submit.lock() = Some(id);
        }
        tracing::span::Id::from_u64(id)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, _: &tracing::Event<'_>) {}
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, id: &tracing::span::Id) {
        let submit = self
            .submit
            .lock()
            .take_if(|submit| *submit == id.into_u64());
        assert!(submit.is_none(), "submit probe");
    }
}

/// What the root's next build runs, once.
type UnmountCell = Rc<std::cell::RefCell<Option<Box<dyn FnOnce()>>>>;

/// A root whose build unmounts the drop receiver the test armed in `UnmountCell`.
#[derive(Clone, StatelessView)]
struct UnmountsReceiver(UnmountCell);

impl StatelessView for UnmountsReceiver {
    fn build(&self, _: &dyn BuildContext) -> impl IntoView {
        let unmount = self.0.borrow_mut().take();
        if let Some(unmount) = unmount {
            unmount();
        }
        SizedBox::new(10.0, 10.0)
    }
}

/// Runs a frame whose build unmounted the receiver of an accepted OS drag, so telling the OS
/// fails, and whose submit then fails too; returns the failure that left the frame.
fn frame_failing_twice(later: LaterFailure) -> String {
    let unmount: UnmountCell = Rc::default();
    let source = Rc::new(FeedbackFailsWhenArmed(AtomicBool::new(false)));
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
    ui_runtime
        .attach_root_widget(&UnmountsReceiver(Rc::clone(&unmount)))
        .expect("root attaches");
    let mut backend = ScriptedSink::always_presents();

    let presentation = ui_runtime.presentation_id();
    let dispatch = ui_runtime.interaction_lane.dispatch_handle();
    let target = ui_runtime.enter(|ui_runtime| {
        let target = dispatch
            .register_local_payload(Rc::new(DropReceiverSlot(Rc::new(AcceptsCopy))))
            .expect("active lane");
        let representations: Arc<[_]> = Arc::from(vec![
            flui_platform::transfer::data::RepresentationDescriptor {
                format: TransferFormat::Text,
                declared_len: None,
            },
        ]);
        let offer = DataTransferOffer::new(
            DataTransferId::new_gen(0, Generation::FIRST),
            representations,
        );
        let hit_target = target.clone();
        let mut hit = move |_position, _kind| {
            let mut result = HitTestResult::new();
            result.add(
                HitTestEntry::new(flui_foundation::RenderId::new(1))
                    .metadata(HitMetadata::new(hit_target.clone())),
            );
            Some(result.path().to_vec())
        };
        ui_runtime.drag.deliver(
            presentation,
            DragDropEvent::Entered {
                offer,
                allowed: TransferActions::COPY,
                position: Some(Point::new(5.0, 5.0)),
            },
            &mut hit,
        );
        target
    });
    // The next build unmounts the receiver, then the frame's OS answer fails.
    *unmount.borrow_mut() = Some(Box::new(move || {
        dispatch
            .unregister_local_payload(target)
            .expect("registered");
    }));
    source.0.store(true, Ordering::SeqCst);
    let subscriber = PanicsAtSubmit {
        failure: later,
        submit: flui_foundation::sync::CrossThreadMutex::new(None),
        next: std::sync::atomic::AtomicU64::new(0),
    };
    let outcome = with_subscriber(subscriber, || {
        catch_unwind(AssertUnwindSafe(|| {
            ui_runtime.enter(|ui_runtime| ui_runtime.render_frame(&mut backend))
        }))
    });
    let failure = outcome.expect_err("the frame fails");
    // The next frame, with the OS healthy again, is not poisoned by either failure. A scene
    // lost in the sink is owed again; one the sink answered before the subscriber failed is not.
    ui_runtime.wait_out_failure_retry_for_test();
    let next = catch_unwind(AssertUnwindSafe(|| {
        ui_runtime.enter(|ui_runtime| ui_runtime.render_frame(&mut backend))
    }))
    .expect("the next frame runs without a failure");
    assert_eq!(
        next,
        matches!(later, LaterFailure::SubmitSpanOpens),
        "the lost scene is presented by the next frame, an answered one is not owed again"
    );
    flui_foundation::panic::payload_text(&*failure)
        .expect("a text payload")
        .to_owned()
}

pub(crate) fn a_failed_withdrawal_outranks_a_scene_lost_in_the_sink() {
    assert_eq!(
        frame_failing_twice(LaterFailure::SubmitSpanOpens),
        "withdrawal failure"
    );
}

pub(crate) fn a_failed_withdrawal_outranks_a_subscriber_failing_after_the_sink_answered() {
    assert_eq!(
        frame_failing_twice(LaterFailure::SubmitSpanExits),
        "withdrawal failure"
    );
}

/// Dropping a `UiRuntime` concludes any pending OS drop with `DropConclusion::Failed` and
/// retires held drag items/observers individually under containment.
pub(crate) fn dropping_runtime_concludes_pending_os_drop_and_retires_drag_entries() {
    use std::cell::RefCell;

    use flui_interaction::drag::{DragItem, DragObserver, DragStart};
    use flui_platform::transfer::drag::AllowedActions;

    struct PendingDropTransport {
        conclusions: RefCell<Vec<(DataTransferId, DropConclusion)>>,
        pending_sender: RefCell<Option<flui_platform::transfer::data::TransferCompleter>>,
    }

    impl DragTransport for PendingDropTransport {
        fn request(
            &self,
            _id: DataTransferId,
            _representation: RepresentationIndex,
            _limits: TransferLimits,
        ) -> TransferRequest {
            let (request, completer) = TransferRequest::pending();
            *self.pending_sender.borrow_mut() = Some(completer);
            request
        }

        fn update_drop_feedback(&self, _id: DataTransferId, _feedback: DropFeedback) {}

        fn conclude_drop(&self, id: DataTransferId, conclusion: DropConclusion) {
            self.conclusions.borrow_mut().push((id, conclusion));
        }
    }

    struct RequestsOnDrop;

    impl DropReceiver for RequestsOnDrop {
        fn drag_entered(&self, _drag: &DragView<'_>, _at: DragPoint) -> DropFeedback {
            DropFeedback {
                accept: Some(TransferActions::COPY),
            }
        }
        fn drag_moved(&self, _drag: &DragView<'_>, _at: DragPoint) -> DropFeedback {
            DropFeedback {
                accept: Some(TransferActions::COPY),
            }
        }
        fn drag_left(&self, _drag: &DragView<'_>) {}
        fn dropped(&self, drag: &DragView<'_>, _at: DragPoint, _action: TransferActions) {
            let _ = drag.request(&TransferFormat::Text, TransferLimits::default());
        }
    }

    struct PanickingDrop(Rc<Cell<usize>>, &'static str);

    impl Drop for PanickingDrop {
        fn drop(&mut self) {
            self.0.set(self.0.get() + 1);
            std::panic::panic_any(self.1);
        }
    }

    struct PanickingObserver(Rc<Cell<usize>>);

    impl DragObserver for PanickingObserver {}

    impl Drop for PanickingObserver {
        fn drop(&mut self) {
            self.0.set(self.0.get() + 1);
            std::panic::panic_any("observer drop failed");
        }
    }

    let transport = Rc::new(PendingDropTransport {
        conclusions: RefCell::new(Vec::new()),
        pending_sender: RefCell::new(None),
    });
    let ui_runtime = UiRuntime::try_new(
        test_window(),
        1.0,
        crate::runtime_services::RuntimeHostServices::new(
            Arc::new(|| {}),
            Arc::new(AtomicBool::new(false)),
            &flui_painting::FontCollection::new(),
            flui_scheduler::ClockSource::Platform,
        )
        .with_data_transfer(Rc::clone(&transport) as Rc<dyn DragTransport>),
    )
    .expect("runtime");
    ui_runtime
        .attach_root_widget(&SizedBox::new(10.0, 10.0))
        .expect("root attaches");

    let presentation = ui_runtime.presentation_id();
    let offer_id = DataTransferId::new_gen(7, Generation::FIRST);
    let drops = Rc::new(Cell::new(0_usize));
    let _session = ui_runtime.enter(|ui_runtime| {
        let target = ui_runtime
            .interaction_lane
            .dispatch_handle()
            .register_local_payload(Rc::new(DropReceiverSlot(Rc::new(RequestsOnDrop))))
            .expect("active lane");
        let representations: Arc<[_]> = Arc::from(vec![
            flui_platform::transfer::data::RepresentationDescriptor {
                format: TransferFormat::Text,
                declared_len: None,
            },
        ]);
        let offer = DataTransferOffer::new(offer_id, representations);
        let mut hit = move |_position, _kind| {
            let mut result = HitTestResult::new();
            result.add(
                HitTestEntry::new(flui_foundation::RenderId::new(1))
                    .metadata(HitMetadata::new(target.clone())),
            );
            Some(result.path().to_vec())
        };
        ui_runtime.drag.deliver(
            presentation,
            DragDropEvent::Entered {
                offer,
                allowed: TransferActions::COPY,
                position: Some(Point::new(5.0, 5.0)),
            },
            &mut hit,
        );
        ui_runtime.drag.deliver(
            presentation,
            DragDropEvent::Dropped {
                id: offer_id,
                action: TransferActions::COPY,
                position: Some(Point::new(5.0, 5.0)),
            },
            &mut hit,
        );

        let first_payload = PanickingDrop(Rc::clone(&drops), "first item drop failed");
        let second_payload = PanickingDrop(Rc::clone(&drops), "second item drop failed");
        let first_item = DragItem::new().with_value(first_payload);
        let second_item = DragItem::new().with_value(second_payload);
        let start = DragStart::new(
            presentation,
            vec![first_item, second_item],
            AllowedActions::within(TransferActions::COPY),
        )
        .observer(Rc::new(PanickingObserver(Rc::clone(&drops))));
        ui_runtime
            .drag
            .handle()
            .start(start)
            .expect("drag session starts")
    });

    // Drop the runtime without calling `stop_presentations`; catch any resumed destructor panic.
    let result = catch_unwind(AssertUnwindSafe(move || {
        drop(ui_runtime);
    }));
    assert!(
        result.is_err(),
        "retiring panicking drag destructors surfaces the first panic rather than aborting"
    );
    assert_eq!(
        *transport.conclusions.borrow(),
        vec![(offer_id, DropConclusion::Failed)],
        "UiRuntime::drop must conclude pending OS drops with Failed"
    );
    assert_eq!(
        drops.get(),
        3,
        "all panicking drag item and observer destructors must run individually under containment"
    );
}
