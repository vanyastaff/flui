use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::PresentationAddress;
use flui_runtime::owner::{
    Delivery, DispatchError, OwnerHost, PublicationError, RecoveryState, RuntimeOperation,
};
use flui_runtime::testing::{HostCall, ScriptedHost};
use flui_runtime::ui_runtime::UiRuntime;
use flui_view::prelude::*;

use crate::owner_publication::{runtime, window};

fn install(owner: &OwnerHost, runtime: UiRuntime) -> PresentationAddress {
    owner
        .publication(owner.prepare_runtime(runtime))
        .expect("publish runtime")
        .commit()
}

fn shared_preparation_survives_checkout_and_publishes_after_return() {
    let owner = OwnerHost::new();
    let primary = install(&owner, runtime());
    let published = Rc::new(Cell::new(None));
    let host = {
        let pending = Rc::new(RefCell::new(None));
        let (preparing, publishing) = (owner.clone(), owner.clone());
        let (kept, published) = (Rc::clone(&pending), Rc::clone(&published));
        ScriptedHost::new()
            .on_frame(move |_, address, runtime| {
                assert_eq!(runtime.id(), address.ui_runtime_id);
                let prepared = preparing
                    .prepare_presentation(address, window())
                    .expect("assembly capabilities survive checkout");
                let refused = preparing
                    .publication(prepared)
                    .expect_err("lease is active");
                assert_eq!(refused.error, PublicationError::Busy);
                kept.replace(Some(refused.prepared));
            })
            .after_turn(move |_, _| {
                let pending = pending.take().expect("complete proposal retained");
                let permit = publishing.publication(pending).expect("lease returned");
                published.set(Some(permit.commit()));
            })
    };
    owner
        .frame_dispatcher(primary)
        .expect("frame authority")
        .deliver(crate::VSYNC, &host)
        .expect("drive");
    assert_eq!(host.continuations(), 0, "no work remains");
    let sibling = published.get().expect("sibling published");
    assert_eq!(primary.ui_runtime_id, sibling.ui_runtime_id);
    assert_ne!(primary.presentation_id, sibling.presentation_id);
    owner
        .frame_dispatcher(sibling)
        .expect("sibling is routable");
}

fn shutdown_withdraws_admission_before_leased_runtime_retires() {
    struct Capture(Rc<Cell<usize>>);
    impl Drop for Capture {
        fn drop(&mut self) {
            self.0.set(self.0.get() + 1);
        }
    }
    let owner = OwnerHost::new();
    let runtime = runtime();
    let retired = Rc::new(Cell::new(0));
    let capture = Capture(Rc::clone(&retired));
    runtime
        .owner_frame()
        .post_frame_handle()
        .schedule(move |_| drop(capture))
        .expect("capture admitted");
    let address = install(&owner, runtime);
    let dispatcher = owner.frame_dispatcher(address).expect("frame authority");
    let host = {
        let (owner, frames) = (owner.clone(), dispatcher.clone());
        let leased = Rc::clone(&retired);
        ScriptedHost::new()
            .on_frame(move |host, _, _| {
                let phase = owner
                    .phase()
                    .expect("active phase")
                    .expect("leased runtime");
                owner.shutdown(host);
                assert_eq!(owner.runtime_count(), 0);
                assert_eq!(owner.runtime_ids().expect("closed membership"), []);
                assert_eq!(
                    owner.phase(),
                    Ok(Some(phase)),
                    "retiring frame remains visible to the platform fence"
                );
                assert_eq!(owner.next_wake(), Err(DispatchError::Busy));
                assert_eq!(
                    frames.deliver(crate::VSYNC, host),
                    Err(DispatchError::Closed)
                );
                assert_eq!(leased.get(), 0, "frame still owns the checked-out runtime");
                host.mark("frame returned");
            })
            .after_turn(move |_, _| {
                assert_eq!(retired.get(), 1, "lease retired before completion");
            })
    };
    assert_eq!(
        dispatcher.deliver(crate::VSYNC, &host),
        Ok(Delivery::Driven)
    );
    assert_eq!(
        host.calls(),
        [
            HostCall::Frame(address),
            HostCall::RetireHost(vec![address], RecoveryState::Healthy),
            HostCall::Mark("frame returned"),
            HostCall::AfterTurn(RecoveryState::Healthy),
        ]
    );
    assert_eq!(owner.runtime_count(), 0);
    assert_eq!(owner.phase(), Ok(None));
    assert_eq!(
        dispatcher.deliver(crate::VSYNC, &host),
        Err(DispatchError::Closed)
    );
}

fn a_failed_frame_is_contained_and_the_fifo_tail_runs() {
    let owner = OwnerHost::new();
    let failures = Rc::new(RefCell::new(Vec::new()));
    let reports = Rc::clone(&failures);
    let first_runtime = runtime();
    first_runtime.set_frame_failure_handler(Some(
        flui_runtime::frame_failure::FrameFailureHandler::new(move |report| {
            assert!(matches!(
                report.kind,
                flui_runtime::frame_failure::FrameFailureKind::CallbackPanic { .. }
            ));
            reports.borrow_mut().push(report.address);
        }),
    ));
    let first = install(&owner, first_runtime);
    let second = install(&owner, runtime());
    let frames = [first, second].map(|address| owner.frame_dispatcher(address).expect("frames"));
    let host = {
        let frames = frames.clone();
        ScriptedHost::new().on_frame(move |host, address, runtime| {
            if runtime.id() != address.ui_runtime_id {
                host.mark("drawn by the other runtime");
            }
            if host.frames().len() == 1 {
                for again in [&frames[1], &frames[0]] {
                    assert_eq!(again.deliver(crate::VSYNC, host), Ok(Delivery::Queued));
                }
                panic!("frame failed");
            }
        })
    };
    // ADR-0258 §1: the frame's panic is contained, not resumed, and the FIFO
    // tail queued behind it runs in the same turn.
    assert_eq!(
        frames[0].deliver(crate::VSYNC, &host),
        Ok(Delivery::Driven),
        "a contained frame panic does not leave the delivery"
    );
    assert_eq!(
        *failures.borrow(),
        [first],
        "the production owner boundary reports its contained failure exactly once"
    );
    assert_eq!(host.frames(), [first, second, first]);
    assert_eq!(host.marks(), [""; 0]);
    owner.continue_work(&host);
    assert_eq!(
        host.frames(),
        [first, second, first],
        "nothing is left over for the next opportunity"
    );
}

/// A listener that panics during owner work finishes its notification round
/// (the next listener still runs) and reaches the UI runtime's failure report
/// as one contained callback panic, with its own message.
fn listener_panic_reaches_the_realm_report() {
    let owner = OwnerHost::new();
    let reports = Rc::new(RefCell::new(Vec::new()));
    let seen = Rc::clone(&reports);
    let ui_runtime = runtime();
    ui_runtime.set_frame_failure_detail(flui_runtime::frame_failure::FrameFailureDetail::Verbatim);
    ui_runtime.set_frame_failure_handler(Some(
        flui_runtime::frame_failure::FrameFailureHandler::new(move |report| {
            let message = match &report.kind {
                flui_runtime::frame_failure::FrameFailureKind::CallbackPanic {
                    message, ..
                } => Some(message.to_string()),
                _ => None,
            };
            seen.borrow_mut().push(message);
        }),
    ));
    let address = install(&owner, ui_runtime);
    let notifier = flui_foundation::ChangeNotifier::new();
    let later = Rc::new(Cell::new(0));
    let _failing = notifier.listen(Rc::new(|| panic!("listener failed")));
    let counted = Rc::clone(&later);
    let _counted = notifier.listen(Rc::new(move || counted.set(counted.get() + 1)));
    let host = ScriptedHost::new().on_frame(move |_, _, _| notifier.notify_listeners());
    let dispatcher = owner.frame_dispatcher(address).expect("dispatcher");

    // ADR-0258 §1: the owner turn contains the panic instead of unwinding.
    dispatcher
        .deliver(crate::VSYNC, &host)
        .expect("frame admitted");

    assert_eq!(later.get(), 1, "the round finished: the next listener ran");
    assert_eq!(
        *reports.borrow(),
        [Some("listener failed".to_owned())],
        "one contained callback panic, one report, with the listener's message"
    );
}

fn bounded_opportunities_preserve_every_frame_when_waking_fails() {
    for wake in [Ok(true), Ok(false), Err("wake failed")] {
        let owner = OwnerHost::new();
        let first = install(&owner, runtime());
        let second = install(&owner, runtime());
        let frames =
            [first, second].map(|address| owner.frame_dispatcher(address).expect("frames"));
        let host = {
            let (owner, frames) = (owner.clone(), frames.clone());
            ScriptedHost::new()
                .on_frame(move |host, _, _| {
                    if host.frames().len() == 1 {
                        for index in 1..80 {
                            assert_eq!(
                                frames[index % 2].deliver(crate::VSYNC, host),
                                Ok(Delivery::Queued)
                            );
                        }
                    }
                })
                .on_request_continuation(move |host| {
                    owner.continue_work(host);
                    match wake {
                        Ok(posted) => posted,
                        Err(message) => std::panic::panic_any(message),
                    }
                })
        };
        for expected_count in [32, 64, 80] {
            let result = flui_foundation::panic::catch(|| {
                if expected_count == 32 {
                    frames[0]
                        .deliver(crate::VSYNC, &host)
                        .expect("initial frame");
                } else {
                    owner.continue_work(&host);
                }
            });
            if wake.is_err() && expected_count != 80 {
                assert_eq!(
                    result
                        .expect_err("wake panic propagates")
                        .payload()
                        .downcast_ref::<&str>(),
                    Some(&"wake failed")
                );
            } else {
                result.expect("opportunity completes");
            }
            let expected: Vec<_> = (0..expected_count)
                .map(|index| if index % 2 == 0 { first } else { second })
                .collect();
            assert_eq!(host.frames(), expected);
        }
        assert_eq!(host.continuations(), 2);
        owner.continue_work(&host);
        assert_eq!(host.frames().len(), 80);
        assert_eq!(host.continuations(), 2);
    }
}

fn nested_native_callbacks_share_one_delivery_budget() {
    let owner = OwnerHost::new();
    let first = install(&owner, runtime());
    let second = install(&owner, runtime());
    let first_driver = owner.frame_dispatcher(first).expect("first");
    let second_driver = owner.frame_dispatcher(second).expect("second");
    let host = {
        let owner = owner.clone();
        ScriptedHost::new().on_frame(move |host, _, _| {
            if owner.drives_now() {
                host.mark("drives inside an operation");
            }
        })
    };
    {
        assert!(!owner.drives_now(), "no callback runs");
        let outer = owner.begin_callback(&host).expect("native callback");
        assert!(!outer.resumes_carried_work());
        assert!(owner.drives_now());
        for _ in 0..20 {
            assert_eq!(
                first_driver.deliver(crate::VSYNC, &host),
                Ok(Delivery::Driven)
            );
        }
        {
            let nested = owner.begin_callback(&host).expect("nested callback");
            assert!(!nested.resumes_carried_work());
            for index in 0..20 {
                let expected = if index < 12 {
                    Delivery::Driven
                } else {
                    Delivery::Queued
                };
                assert_eq!(owner.drives_now(), expected == Delivery::Driven);
                assert_eq!(second_driver.deliver(crate::VSYNC, &host), Ok(expected));
            }
        }
        assert_eq!(host.frames().len(), 32);
        assert_eq!(
            host.continuations(),
            0,
            "post only after the physical callback"
        );
    }
    assert_eq!(host.continuations(), 1);
    {
        let continuation = owner.begin_callback(&host).expect("continuation callback");
        assert!(continuation.resumes_carried_work());
    }
    let expected: Vec<_> = std::iter::repeat_n(first, 20)
        .chain(std::iter::repeat_n(second, 20))
        .collect();
    assert_eq!(host.marks(), [""; 0], "an operation runs");
    assert_eq!(host.frames(), expected);
    assert_eq!(host.continuations(), 1);
}

fn runtime_background_work_shares_frame_order_without_an_extra_frame() {
    let owner = OwnerHost::new();
    let first = install(&owner, runtime());
    let background = runtime();
    let ran = Rc::new(Cell::new(false));
    let seen = Rc::clone(&ran);
    let _task = background
        .owner_frame()
        .async_driver()
        .spawn_local(Box::pin(async move {
            ran.set(true);
        }));
    let second = install(&owner, background);
    let frames = owner.frame_dispatcher(first).expect("frame target");
    let work = owner
        .runtime_dispatcher(second.ui_runtime_id)
        .expect("runtime authority");
    let host = {
        let (frames, work) = (frames.clone(), work.clone());
        ScriptedHost::new()
            .on_frame(move |host, _, _| {
                if host.frames().len() == 1 {
                    assert_eq!(
                        work.deliver(RuntimeOperation::Background, host),
                        Ok(Delivery::Queued)
                    );
                    assert_eq!(frames.deliver(crate::VSYNC, host), Ok(Delivery::Queued));
                }
            })
            .after_turn(move |host, _| {
                if seen.take() {
                    host.mark("the task ran");
                }
            })
    };
    frames
        .deliver(crate::VSYNC, &host)
        .expect("drive shared FIFO");
    let turn_ended = HostCall::AfterTurn(RecoveryState::Healthy);
    assert_eq!(
        host.calls(),
        [
            HostCall::Frame(first),
            turn_ended.clone(),
            HostCall::Background(second.ui_runtime_id),
            turn_ended.clone(),
            HostCall::Mark("the task ran"),
            HostCall::Frame(first),
            turn_ended,
        ],
        "three operations fit one callback"
    );
    owner.shutdown(&host);
    assert_eq!(
        work.deliver(RuntimeOperation::Background, &host),
        Err(DispatchError::Closed)
    );
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TextServiceCase {
    Ready,
    Close,
    Replace,
    Drop,
    Panic,
    Unavailable,
}

#[derive(Clone, StatefulView)]
struct DeliveredAuthoredText {
    size: Rc<Cell<f64>>,
    rebuild: Rc<RefCell<Option<flui_view::RebuildHandle>>>,
}

struct DeliveredAuthoredTextState(Rc<RefCell<Option<flui_view::RebuildHandle>>>);

impl StatefulView for DeliveredAuthoredText {
    type State = DeliveredAuthoredTextState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        DeliveredAuthoredTextState(Rc::clone(&self.rebuild))
    }
}

impl ViewState<DeliveredAuthoredText> for DeliveredAuthoredTextState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        *self.0.borrow_mut() = Some(ctx.rebuild_handle());
    }

    fn build(&self, view: &DeliveredAuthoredText, _: &dyn BuildContext) -> impl IntoView {
        let text = if view.size.get() == 14.0 {
            "native sizing owner"
        } else {
            "replacement text"
        };
        flui_widgets::Text::new(text)
            .style(flui_painting::typography::TextStyle::default().with_font_size(view.size.get()))
    }
}

fn detached_text_service_returns_the_runtime_before_native_reentry(case: TextServiceCase) {
    struct Sink<'a> {
        scenes: &'a Cell<usize>,
        painted: &'a RefCell<Vec<(String, Vec<f64>)>>,
    }
    impl flui_runtime::sink::FrameSink for Sink<'_> {
        fn surface_size(&mut self) -> (u32, u32) {
            (400, 400)
        }
        fn submit(
            &mut self,
            _epoch: flui_foundation::FrameEpoch,
            scene: flui_layer::ScenePublication,
        ) -> flui_runtime::sink::SubmitVerdict {
            let tree = scene.scene.flatten();
            let mut registry = flui_painting::glyphs::FontRegistry::with_owned_sources();
            let mut painted = Vec::new();
            for (_, node) in tree.iter() {
                let flui_layer::Layer::Picture(picture) = node.layer() else {
                    continue;
                };
                for command in picture.picture() {
                    let flui_painting::DrawOp::Paragraph { paragraph, .. } = &command.op else {
                        continue;
                    };
                    let mut sizes = Vec::new();
                    for run in paragraph.runs() {
                        let key = registry.prepare_run(&run).expect("actual submitted font");
                        sizes.extend(run.placed_glyphs(key, (0.0, 0.0), (0.0, 0.0), 1.0).map(
                            |glyph| {
                                // The painted key holds the run's size,
                                // rounded to the key's step.
                                assert_eq!(
                                    glyph.key.size(),
                                    flui_painting::glyphs::GlyphKey::rounded_size(run.font_size()),
                                    "the painted glyph is keyed at its run's size"
                                );
                                f64::from(run.font_size())
                            },
                        ));
                    }
                    painted.push((paragraph.text().to_owned(), sizes));
                }
            }
            self.painted.replace(painted);
            self.scenes.set(self.scenes.get() + 1);
            flui_runtime::sink::SubmitVerdict::Presented
        }
    }
    struct Effects {
        owner: OwnerHost,
        admission: RefCell<flui_painting::TextSizingAdmission>,
        scenes: Cell<usize>,
        requests: Cell<usize>,
        painted: RefCell<Vec<(String, Vec<f64>)>>,
        case: TextServiceCase,
        authored_size: Rc<Cell<f64>>,
        rebuild: Rc<RefCell<Option<flui_view::RebuildHandle>>>,
    }
    impl Effects {
        fn draw(&self, runtime: &mut UiRuntime) {
            let _ = runtime.pump(
                &mut flui_runtime::pump::SampledClock(web_time::Instant::now()),
                &mut Sink {
                    scenes: &self.scenes,
                    painted: &self.painted,
                },
            );
        }
        fn size(
            &self,
            host: &ScriptedHost,
            frontier: flui_runtime::owner::TextSizingFrontier,
        ) -> Option<flui_runtime::owner::TextSizingFrontier> {
            self.requests.set(self.requests.get() + 1);
            assert_eq!(self.scenes.get(), 0, "partial geometry was not submitted");
            let proposal = self
                .owner
                .prepare_presentation(frontier.address(), window())
                .expect("native service can assemble a sibling");
            let publication = self
                .owner
                .publication(proposal)
                .expect("runtime checkout returned before native service");
            drop(publication);
            if self.case == TextServiceCase::Close {
                self.owner
                    .presentation_dispatcher(frontier.address())
                    .expect("current native service target")
                    .close(host)
                    .expect("native reentry closes the exact presentation");
                assert_eq!(
                    frontier.settle(flui_runtime::ui_runtime::TextSizingSettlement::Ready, host),
                    Err(DispatchError::PresentationClosing),
                    "a late numeric reply cannot cross close admission"
                );
            } else {
                if self.requests.get() == 1 {
                    if self.case == TextServiceCase::Drop {
                        return None;
                    }
                    assert!(
                        self.case != TextServiceCase::Panic,
                        "native sizing service failed after receiving the frontier"
                    );
                    if self.case == TextServiceCase::Replace {
                        let size = Rc::clone(&self.authored_size);
                        let rebuild = Rc::clone(&self.rebuild);
                        assert_eq!(
                            self.owner
                                .presentation_dispatcher(frontier.address())
                                .expect("addressed authored replacement")
                                .test_callback(
                                    Box::new(move |_| {
                                        size.set(22.75);
                                        let handle = rebuild
                                            .borrow()
                                            .as_ref()
                                            .expect("mounted authored state's lifecycle handle")
                                            .clone();
                                        handle
                                            .schedule(flui_foundation::RebuildReason::StateChange);
                                    }),
                                    host
                                ),
                            Ok(Delivery::Queued),
                            "authored input is accepted before the old numeric settlement"
                        );
                    }
                }
                let answers: Vec<_> = frontier
                    .requests()
                    .iter()
                    .map(|request| {
                        (
                            *request,
                            flui_foundation::TextSize::try_new(request.size.value() * 1.5)
                                .expect("finite native answer"),
                        )
                    })
                    .collect();
                self.admission
                    .borrow_mut()
                    .admit(answers)
                    .expect("host admits into its sole numeric source");
                frontier
                    .settle(flui_runtime::ui_runtime::TextSizingSettlement::Ready, host)
                    .expect("same owner accepts the detached reply");
            }
            None
        }
    }
    let owner = OwnerHost::new();
    let host = flui_testing::text_store_host::RecordingTextStoreHost::new();
    let focus = flui_interaction::focus::FocusNode::new();
    let authored_size = Rc::new(Cell::new(14.0));
    let rebuild = Rc::new(RefCell::new(None));
    let runtime = if case == TextServiceCase::Unavailable {
        UiRuntime::try_new(
            window().with_text_store_host(Some(host.clone())),
            1.0,
            flui_runtime::ui_runtime::RuntimeHostServices::new(
                std::sync::Arc::new(|| {}),
                std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
                &flui_painting::FontCollection::new(),
                flui_scheduler::ClockSource::Platform,
            ),
        )
        .expect("runtime with real text-store host")
    } else {
        runtime()
    };
    if case == TextServiceCase::Unavailable {
        runtime
            .attach_root_widget(
                &flui_widgets::EditableText::new(
                    flui_widgets::TextEditingController::with_text("native sizing owner"),
                    Rc::clone(&focus),
                )
                .text_style(flui_painting::typography::TextStyle::default().with_font_size(14.0)),
            )
            .expect("mount real editable document");
    } else if case == TextServiceCase::Replace {
        runtime
            .attach_root_widget(&DeliveredAuthoredText {
                size: Rc::clone(&authored_size),
                rebuild: Rc::clone(&rebuild),
            })
            .expect("mount retained authored state before native delivery");
    } else {
        runtime
            .attach_root_widget(&flui_widgets::Text::new("native sizing owner"))
            .expect("mount actual text before native delivery");
    }
    let address = install(&owner, runtime);
    let (_, admission) = flui_painting::TextSizing::captured();
    let effects = Rc::new(Effects {
        owner: owner.clone(),
        admission: RefCell::new(admission),
        scenes: Cell::new(0),
        requests: Cell::new(0),
        painted: RefCell::new(Vec::new()),
        case,
        authored_size,
        rebuild,
    });
    let drawing = Rc::clone(&effects);
    // A host that measures no text refuses every request for a size.
    let mut native = ScriptedHost::new().on_frame(move |_, _, runtime| drawing.draw(runtime));
    if case != TextServiceCase::Unavailable {
        let sizing = Rc::clone(&effects);
        native = native.on_text_sizing(move |host, frontier, _| sizing.size(host, frontier));
    }
    let dispatcher = owner.frame_dispatcher(address).expect("frame authority");
    if case == TextServiceCase::Unavailable {
        dispatcher
            .deliver(crate::VSYNC, &native)
            .expect("commit original editable geometry");
        let _ = focus.request_focus();
        dispatcher
            .deliver(crate::VSYNC, &native)
            .expect("attach the focused native text store");
        assert!(host.focused_store().is_some());
        effects.scenes.set(0);
        effects.painted.borrow_mut().clear();
    }
    let source = effects.admission.borrow().source();
    owner
        .presentation_dispatcher(address)
        .expect("captured policy authority")
        .install_captured_text_sizing(source.clone(), &native)
        .expect("install the native owner's read source");
    let delivered = flui_foundation::panic::catch(|| dispatcher.deliver(crate::VSYNC, &native));
    if case == TextServiceCase::Panic {
        let failure = delivered.expect_err("native failure remains authoritative");
        assert_eq!(
            failure.payload().downcast_ref::<&str>(),
            Some(&"native sizing service failed after receiving the frontier")
        );
    } else {
        delivered
            .expect("healthy detached effect")
            .expect("drive missing text");
    }
    assert_eq!(
        effects.requests.get(),
        match case {
            TextServiceCase::Unavailable => 0,
            // The replacement asks for its own sizes in the same delivery.
            TextServiceCase::Replace => 2,
            _ => 1,
        }
    );
    // An answer given while the host is asked shows the frame that waited for it in the same delivery.
    assert_eq!(
        effects.scenes.get(),
        usize::from(matches!(
            case,
            TextServiceCase::Ready | TextServiceCase::Replace
        )),
        "one scene, of the replacement where the input came before the answer"
    );
    if case == TextServiceCase::Unavailable {
        use flui_platform::text::store::{
            LockGrant, LockOutcome, LockTiming, TextStoreError,
            utf16::{Utf16Offset, Utf16Range},
        };
        for _ in 0..3 {
            dispatcher
                .deliver(crate::VSYNC, &native)
                .expect("unchanged unavailable source remains parked");
        }
        assert_eq!(effects.scenes.get(), 0);
        let store = host
            .focused_store()
            .expect("park retains document editing authority");
        assert_eq!(
            store.request_lock(
                LockGrant::read_write(|session| {
                    assert_eq!(
                        session.rect_for_range(Utf16Range::collapsed(Utf16Offset::new(0))),
                        Err(TextStoreError::NoLayout)
                    );
                    let end = session.document_len();
                    session
                        .replace(
                            Utf16Range::try_new(Utf16Offset::new(0), end)
                                .expect("the whole document is an ordered range"),
                            "edited document",
                        )
                        .expect("document edit can repair parked geometry");
                }),
                LockTiming::Sync
            ),
            Ok(LockOutcome::Granted)
        );
        dispatcher
            .deliver(crate::VSYNC, &native)
            .expect("changed document remains unavailable without a producer");
        assert_eq!(effects.scenes.get(), 0);
        // The host gains its native service.
        let sizing = Rc::clone(&effects);
        let native = native.on_text_sizing(move |host, frontier, _| sizing.size(host, frontier));
        owner
            .presentation_dispatcher(address)
            .expect("exact native readiness target")
            .service_text_sizing_source(&source, &native)
            .expect("actual native authority now accepts the frontier");
        dispatcher
            .deliver(crate::VSYNC, &native)
            .expect("edited document resumes after numeric admission");
        assert_eq!(effects.scenes.get(), 1);
        assert_eq!(
            effects.requests.get(),
            1,
            "the host without a native service was asked nothing of it"
        );
        let painted = effects.painted.borrow();
        let (_, sizes) = painted
            .iter()
            .find(|(text, _)| text == "edited document")
            .expect("edited document reaches submitted geometry");
        assert_ne!(sizes.as_slice(), [] as [f64; 0]);
        assert!(sizes.iter().all(|size| (*size - 21.0).abs() < 0.001));
        return;
    }
    if case == TextServiceCase::Close {
        assert!(matches!(
            dispatcher.deliver(crate::VSYNC, &native),
            Err(DispatchError::UnknownPresentation | DispatchError::UnknownRuntime)
        ));
    } else {
        if matches!(case, TextServiceCase::Drop | TextServiceCase::Panic) {
            owner
                .presentation_dispatcher(address)
                .expect("retained native authority")
                .service_text_sizing_source(&source, &native)
                .expect("explicit ready opportunity recovers the accepted tail");
        }
        dispatcher
            .deliver(crate::VSYNC, &native)
            .expect("resume admitted text");
        if case == TextServiceCase::Replace {
            assert_eq!(
                effects.requests.get(),
                2,
                "replacement has its own authored frontier"
            );
        }
        assert_eq!(effects.scenes.get(), 1);
        let painted = effects.painted.borrow();
        let (text, expected_size) = if case == TextServiceCase::Replace {
            ("replacement text", 34.125)
        } else {
            ("native sizing owner", 21.0)
        };
        let (_, sizes) = painted
            .iter()
            .find(|(actual, _)| actual == text)
            .expect("intended text was actually submitted");
        assert_ne!(sizes.as_slice(), [] as [f64; 0]);
        assert!(
            sizes
                .iter()
                .all(|size| (*size - expected_size).abs() < 0.001)
        );
        assert_eq!(
            effects.requests.get(),
            if matches!(
                case,
                TextServiceCase::Replace | TextServiceCase::Drop | TextServiceCase::Panic
            ) {
                2
            } else {
                1
            },
            "the accepted frontier settled once"
        );
    }
}

fn detached_text_service_can_publish_after_checkout() {
    detached_text_service_returns_the_runtime_before_native_reentry(TextServiceCase::Ready);
}

fn detached_text_service_reentry_cannot_settle_a_closed_presentation() {
    detached_text_service_returns_the_runtime_before_native_reentry(TextServiceCase::Close);
}

fn detached_text_service_cannot_commit_obsolete_authored_text() {
    detached_text_service_returns_the_runtime_before_native_reentry(TextServiceCase::Replace);
}

fn detached_text_service_recovers_dropped_and_panicking_receipts() {
    for case in [TextServiceCase::Drop, TextServiceCase::Panic] {
        detached_text_service_returns_the_runtime_before_native_reentry(case);
    }
}

fn default_text_service_parks_geometry_but_allows_document_repair() {
    detached_text_service_returns_the_runtime_before_native_reentry(TextServiceCase::Unavailable);
}

#[test]
fn owner_delivery_contract() {
    crate::table_test::run_table(
        "owner_delivery_contract",
        &[
            (
                "default_text_service_parks_geometry_but_allows_document_repair",
                default_text_service_parks_geometry_but_allows_document_repair as fn(),
            ),
            (
                "detached_text_service_cannot_commit_obsolete_authored_text",
                detached_text_service_cannot_commit_obsolete_authored_text as fn(),
            ),
            (
                "detached_text_service_recovers_dropped_and_panicking_receipts",
                detached_text_service_recovers_dropped_and_panicking_receipts as fn(),
            ),
            (
                "detached_text_service_can_publish_after_checkout",
                detached_text_service_can_publish_after_checkout as fn(),
            ),
            (
                "detached_text_service_reentry_cannot_settle_a_closed_presentation",
                detached_text_service_reentry_cannot_settle_a_closed_presentation as fn(),
            ),
            (
                "runtime_background_work_shares_frame_order_without_an_extra_frame",
                runtime_background_work_shares_frame_order_without_an_extra_frame as fn(),
            ),
            (
                "nested_native_callbacks_share_one_delivery_budget",
                nested_native_callbacks_share_one_delivery_budget as fn(),
            ),
            (
                "bounded_opportunities_preserve_every_frame_when_waking_fails",
                bounded_opportunities_preserve_every_frame_when_waking_fails as fn(),
            ),
            (
                "shared_preparation_survives_checkout_and_publishes_after_return",
                shared_preparation_survives_checkout_and_publishes_after_return as fn(),
            ),
            (
                "shutdown_withdraws_admission_before_leased_runtime_retires",
                shutdown_withdraws_admission_before_leased_runtime_retires as fn(),
            ),
            (
                "a_failed_frame_is_contained_and_the_fifo_tail_runs",
                a_failed_frame_is_contained_and_the_fifo_tail_runs as fn(),
            ),
            (
                "listener_panic_reaches_the_realm_report",
                listener_panic_reaches_the_realm_report as fn(),
            ),
        ],
    );
}
