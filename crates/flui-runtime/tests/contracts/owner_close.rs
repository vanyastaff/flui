use flui_view::LifecycleContext;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_runtime::owner::{Delivery, DispatchError, OwnerHost, PublicationError, RecoveryState};
use flui_runtime::testing::{HostCall, ScriptedHost};
use flui_view::prelude::StatefulView;

use crate::owner_publication::{runtime, window};

#[derive(Clone, StatefulView)]
struct MotionProbe {
    observation: Rc<RefCell<Option<MotionObservation>>>,
    cancellation_failure: Option<&'static str>,
    closing_peers: Rc<RefCell<Vec<flui_animation::AnimationController>>>,
}

struct MotionObservation {
    registry: flui_animation::Vsync,
    controller: flui_animation::AnimationController,
    run: flui_animation::AnimationRunFuture,
    outcomes: Rc<RefCell<Vec<bool>>>,
}

struct MotionProbeState {
    owner: flui_animation::DrivenController,
    observation: Rc<RefCell<Option<MotionObservation>>>,
    cancellation_failure: Option<&'static str>,
    closing_peers: Rc<RefCell<Vec<flui_animation::AnimationController>>>,
}

impl flui_view::StatefulView for MotionProbe {
    type State = MotionProbeState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        MotionProbeState {
            owner: flui_animation::AnimationController::builder(std::time::Duration::from_secs(1))
                .build_on(None),
            observation: Rc::clone(&self.observation),
            cancellation_failure: self.cancellation_failure,
            closing_peers: Rc::clone(&self.closing_peers),
        }
    }
}

impl flui_view::ViewState<MotionProbe> for MotionProbeState {
    fn init_state(&mut self, ctx: &dyn flui_view::LifecycleContext) {
        let registry =
            flui_view::environment::VsyncScope::maybe_of(ctx).expect("runtime motion scope");
        self.owner.rebind(Some(&registry)).expect("live registry");
        let run = self.owner.controller().forward().expect("bound owner runs");
        let outcomes = Rc::new(RefCell::new(Vec::new()));
        let recorded = Rc::clone(&outcomes);
        let reentrant = registry.clone();
        let failure = self.cancellation_failure;
        let closing_peers = Rc::clone(&self.closing_peers);
        run.when_complete_or_cancel(move |result| {
            recorded.borrow_mut().push(result.is_err());
            let peers = closing_peers.borrow().clone();
            for peer in peers {
                assert!(
                    matches!(
                        peer.forward(),
                        Err(flui_animation::AnimationError::Disposed)
                    ),
                    "every closing kernel refuses work before cancellation callouts"
                );
            }
            // A new owner bound to the closing registry from inside its own
            // cancellation delivery leaves the close intact.
            let peer =
                flui_animation::AnimationController::builder(std::time::Duration::from_secs(1))
                    .build_on(Some(&reentrant));
            drop(peer);
            if let Some(failure) = failure {
                std::panic::panic_any(failure);
            }
        });
        self.observation.replace(Some(MotionObservation {
            registry,
            controller: self.owner.controller().clone(),
            run,
            outcomes,
        }));
    }

    fn build(&self, _: &MotionProbe, _: &dyn flui_view::BuildContext) -> impl flui_view::IntoView {
        flui_widgets::SizedBox::square(20.0)
    }
}

/// A sink that presents every frame it is given.
struct DiscardSink;

impl flui_runtime::sink::FrameSink for DiscardSink {
    fn surface_size(&mut self) -> (u32, u32) {
        (100, 100)
    }

    fn submit(
        &mut self,
        _epoch: flui_foundation::FrameEpoch,
        _scene: flui_layer::ScenePublication,
    ) -> flui_runtime::sink::SubmitVerdict {
        flui_runtime::sink::SubmitVerdict::Presented
    }
}

fn stopping_the_realm_mid_animation_cancels_every_run() {
    use flui_animation::Animation;
    use flui_runtime::pump::SampledClock;
    use std::future::Future;
    use std::pin::Pin;
    use std::task::{Context, Poll, Waker};
    use std::time::Duration;

    for (addressed, incoming, first_failure, next_failure) in [
        (false, false, None, None),
        (false, false, Some("first cancellation"), None),
        (false, false, None, Some("next cancellation")),
        (
            false,
            false,
            Some("first cancellation"),
            Some("next cancellation"),
        ),
        (false, true, None, None),
        (
            false,
            true,
            Some("first cancellation"),
            Some("next cancellation"),
        ),
        (true, false, None, None),
        (true, false, Some("first cancellation"), None),
    ] {
        let mut runtime = runtime();
        let primary = runtime.presentation_id();
        let second = runtime
            .assemble_presentation(window())
            .expect("the presentation is assembled");
        let sibling = runtime.install_presentation(second);
        let first = Rc::new(RefCell::new(None));
        let next = Rc::new(RefCell::new(None));
        let closing_peers = Rc::new(RefCell::new(Vec::new()));
        for (id, observation, cancellation_failure) in [
            (primary, Rc::clone(&first), first_failure),
            (sibling, Rc::clone(&next), next_failure),
        ] {
            runtime
                .attach_root_widget_to(
                    id,
                    &MotionProbe {
                        observation,
                        cancellation_failure,
                        closing_peers: Rc::clone(&closing_peers),
                    },
                )
                .expect("mount motion owner");
        }
        runtime.enter(|runtime| {
            for id in [primary, sibling] {
                runtime.presentation_widgets_for_test(id).draw_frame();
            }
        });
        let mut first = first.take().expect("primary mounted");
        let mut next = next.take().expect("sibling mounted");
        closing_peers.borrow_mut().push(first.controller.clone());
        if !addressed {
            closing_peers.borrow_mut().push(next.controller.clone());
        }
        // Two frames of the runtime's own pump, 20 ms apart, advance both
        // presentations' runs off their anchor.
        let start = web_time::Instant::now();
        for elapsed in [Duration::ZERO, Duration::from_millis(20)] {
            let _ = runtime.pump(&mut SampledClock(start + elapsed), &mut DiscardSink);
        }
        assert!(first.controller.value() > 0.0 && first.controller.is_animating());
        assert!(next.controller.value() > 0.0 && next.controller.is_animating());
        let mut runtime = Some(runtime);
        let result = flui_foundation::panic::catch(|| {
            if incoming {
                let _unwinding_runtime = runtime.take();
                std::panic::panic_any("outer runtime shutdown");
            } else if addressed {
                assert!(
                    runtime
                        .as_mut()
                        .expect("resident runtime")
                        .close_presentation_entered(primary)
                );
            } else {
                drop(runtime.take());
            }
        });
        let expected_failure = if incoming {
            Some("outer runtime shutdown")
        } else {
            first_failure.or(next_failure)
        };
        assert_eq!(result.is_err(), expected_failure.is_some());
        if let Err(failure) = result {
            assert_eq!(
                failure.payload().downcast_ref::<&str>().copied(),
                expected_failure
            );
        }
        assert!(first.registry.is_empty(), "primary seat is withdrawn");
        assert!(matches!(
            Pin::new(&mut first.run).poll(&mut Context::from_waker(Waker::noop())),
            Poll::Ready(Err(_))
        ));
        assert_eq!(*first.outcomes.borrow(), [true], "one cancellation");
        if addressed {
            assert!(matches!(
                Pin::new(&mut next.run).poll(&mut Context::from_waker(Waker::noop())),
                Poll::Pending
            ));
            let before = next.controller.value();
            let _ = runtime.as_mut().expect("resident runtime").pump(
                &mut SampledClock(start + Duration::from_millis(40)),
                &mut DiscardSink,
            );
            assert!(next.controller.value() > before, "surviving run advances");
            closing_peers.borrow_mut().push(next.controller.clone());
            drop(runtime.take());
        }
        let outcome = Pin::new(&mut next.run).poll(&mut Context::from_waker(Waker::noop()));
        assert!(
            next.registry.is_empty(),
            "every stopped presentation withdraws motion: addressed={addressed}, incoming={incoming}, outcome={outcome:?}"
        );
        assert!(matches!(outcome, Poll::Ready(Err(_))));
        assert_eq!(
            *next.outcomes.borrow(),
            [true],
            "sibling cancellation arrives once"
        );
    }
}

fn close_fences_new_work_but_preserves_earlier_frames_and_the_surviving_runtime() {
    let owner = OwnerHost::new();
    let first = owner
        .publication(owner.prepare_runtime(runtime()))
        .expect("runtime")
        .commit();
    let proposal = owner
        .prepare_presentation(first, window())
        .expect("sibling");
    let sibling = owner
        .publication(proposal)
        .expect("publish sibling")
        .commit();
    let close = owner
        .presentation_dispatcher(first)
        .expect("close authority");
    let [first_frames, sibling_frames] =
        [first, sibling].map(|address| owner.frame_dispatcher(address).expect("frames"));
    let pending = owner
        .prepare_presentation(first, window())
        .expect("prepare before close admission");
    let host = {
        let frames = first_frames.clone();
        let (drawing, retiring) = (owner.clone(), owner.clone());
        let retired = first_frames.clone();
        let (pending, publishing) = (RefCell::new(Some(pending)), owner.clone());
        ScriptedHost::new()
            .on_frame(move |host, address, runtime| {
                if runtime.id() != address.ui_runtime_id {
                    host.mark("drawn by another runtime");
                }
                if host.frames().len() > 1 {
                    return;
                }
                assert_eq!(frames.deliver(crate::VSYNC, host), Ok(Delivery::Queued));
                assert_eq!(close.close(host), Ok(Delivery::Queued));
                assert_eq!(
                    frames.deliver(crate::VSYNC, host),
                    Err(DispatchError::PresentationClosing)
                );
                assert_eq!(close.close(host), Err(DispatchError::PresentationClosing));
                let refused = drawing
                    .prepare_presentation(first, window())
                    .expect_err("closing authorizer");
                assert_eq!(refused.error, PublicationError::PresentationClosing);
                drop(refused);
            })
            .on_retire_presentation(move |host, _, _| {
                assert_eq!(
                    retired.deliver(crate::VSYNC, host),
                    Err(DispatchError::UnknownPresentation)
                );
                assert_eq!(retiring.runtime_count(), 1);
                assert_eq!(
                    sibling_frames.deliver(crate::VSYNC, host),
                    Ok(Delivery::Queued)
                );
            })
            .after_turn(move |_, _| {
                if let Some(prepared) = pending.take() {
                    let refused = publishing
                        .publication(prepared)
                        .expect_err("prepared sibling lost its authorizer at close admission");
                    assert_eq!(refused.error, PublicationError::PresentationClosing);
                }
            })
    };
    first_frames
        .deliver(crate::VSYNC, &host)
        .expect("first turn");
    let turn_ended = HostCall::AfterTurn(RecoveryState::Healthy);
    assert_eq!(
        host.calls(),
        [
            HostCall::Frame(first),
            turn_ended.clone(),
            HostCall::Frame(first),
            turn_ended.clone(),
            HostCall::RetirePresentation(first, Some(sibling)),
            turn_ended.clone(),
            HostCall::Frame(sibling),
            turn_ended,
        ],
        "finite work fits the callback"
    );
    owner
        .runtime_dispatcher(first.ui_runtime_id)
        .expect("runtime authority survives primary close");
    assert_eq!(
        owner
            .runtime_status(first.ui_runtime_id)
            .expect("surviving runtime")
            .primary,
        sibling
    );
    owner
        .prepare_presentation(sibling, window())
        .expect("surviving authorizer works");
}

fn native_close_failure_preserves_first_error_and_does_not_restore_the_runtime() {
    struct Capture;
    impl Drop for Capture {
        fn drop(&mut self) {
            panic!("callback retirement");
        }
    }
    let owner = OwnerHost::new();
    let runtime = runtime();
    let capture = Capture;
    runtime
        .owner_frame()
        .post_frame_handle()
        .schedule(move |_| drop(capture))
        .expect("capture");
    let address = owner
        .publication(owner.prepare_runtime(runtime))
        .expect("runtime")
        .commit();
    let host = {
        let owner = owner.clone();
        ScriptedHost::new().on_retire_presentation(move |_, _, _| {
            assert_eq!(owner.runtime_count(), 0);
            panic!("native retirement");
        })
    };
    let closing = owner
        .presentation_dispatcher(address)
        .expect("close authority");
    let failure =
        flui_foundation::panic::catch(|| closing.close(&host)).expect_err("first failure resumes");
    assert_eq!(
        failure.payload().downcast_ref::<&str>(),
        Some(&"native retirement")
    );
    assert_eq!(
        host.calls(),
        [
            HostCall::RetirePresentation(address, None),
            HostCall::AfterTurn(RecoveryState::PreservingFailure),
        ]
    );
    assert_eq!(owner.runtime_count(), 0);
    assert_eq!(closing.close(&host), Err(DispatchError::UnknownRuntime));
    let next = owner
        .publication(owner.prepare_runtime(crate::owner_publication::runtime()))
        .expect("next install")
        .commit();
    assert_eq!(owner.runtime_count(), 1);
    owner
        .frame_dispatcher(next)
        .expect("next runtime is routable");
}

/// Counts its state's `dispose` calls.
#[derive(Clone, StatefulView)]
struct DisposeProbe {
    disposed: Rc<Cell<usize>>,
}

struct DisposeProbeState {
    disposed: Rc<Cell<usize>>,
}

impl flui_view::StatefulView for DisposeProbe {
    type State = DisposeProbeState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        DisposeProbeState {
            disposed: Rc::clone(&self.disposed),
        }
    }
}

impl flui_view::ViewState<DisposeProbe> for DisposeProbeState {
    fn build(&self, _: &DisposeProbe, _: &dyn flui_view::BuildContext) -> impl flui_view::IntoView {
        flui_widgets::SizedBox::square(20.0)
    }

    fn dispose(&mut self) {
        self.disposed.set(self.disposed.get() + 1);
    }
}

/// An incoming unwind is a held failure: a UI runtime dropped during one
/// skips its optional callbacks (`dispose`) and the unwinding failure stays
/// the one caught; dropped healthy, it disposes its tree (ADR-0281).
fn a_runtime_dropped_during_an_unwind_skips_dispose() {
    for incoming in [false, true] {
        let runtime = runtime();
        let disposed = Rc::new(Cell::new(0));
        runtime
            .attach_root_widget_to(
                runtime.presentation_id(),
                &DisposeProbe {
                    disposed: Rc::clone(&disposed),
                },
            )
            .expect("mount dispose probe");
        let id = runtime.presentation_id();
        runtime.enter(|runtime| runtime.presentation_widgets_for_test(id).draw_frame());
        let result = flui_foundation::panic::catch(move || {
            let _runtime = runtime;
            if incoming {
                std::panic::panic_any("outer runtime shutdown");
            }
        });
        if incoming {
            let failure = result.expect_err("the outer failure unwinds");
            assert_eq!(
                failure.payload().downcast_ref::<&str>().copied(),
                Some("outer runtime shutdown")
            );
            assert_eq!(disposed.get(), 0, "no dispose runs during an unwind");
        } else {
            assert!(result.is_ok(), "a healthy drop does not panic");
            assert_eq!(disposed.get(), 1, "a healthy drop disposes the tree");
        }
    }
}
#[test]
fn owner_close_contract() {
    crate::table_test::run_table(
        "owner_close_contract",
        &[
            (
                "stopping_the_realm_mid_animation_cancels_every_run",
                stopping_the_realm_mid_animation_cancels_every_run,
            ),
            (
                "close_fences_new_work_but_preserves_earlier_frames_and_the_surviving_runtime",
                close_fences_new_work_but_preserves_earlier_frames_and_the_surviving_runtime
                    as fn(),
            ),
            (
                "native_close_failure_preserves_first_error_and_does_not_restore_the_runtime",
                native_close_failure_preserves_first_error_and_does_not_restore_the_runtime
                    as fn(),
            ),
            (
                "a_runtime_dropped_during_an_unwind_skips_dispose",
                a_runtime_dropped_during_an_unwind_skips_dispose,
            ),
        ],
    );
}
