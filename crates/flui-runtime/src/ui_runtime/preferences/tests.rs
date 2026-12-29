//! Synchronous same-presentation replacement is below OwnerHost's queued lease
//! boundary. These private fixtures invoke the real query/diagnostic path.
use super::*;
use flui_foundation::{ManualClock, geometry::Offset};
use flui_painting::TextSizing;
use flui_platform::Distance;
use flui_view::prelude::*;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::{
    cell::Cell,
    sync::{Arc, atomic::AtomicBool},
};

type Callback = RefCell<Option<Box<dyn FnOnce()>>>;

thread_local! {
    static QUERY: Callback = RefCell::new(None);
    static DIAGNOSTIC: Callback = RefCell::new(None);
}

fn invoke(slot: &'static std::thread::LocalKey<Callback>) {
    let callback = slot.with(|slot| slot.borrow_mut().take());
    if let Some(callback) = callback {
        callback();
    }
}

/// A headless window that plays its haptics on `haptics`.
fn haptic_window(
    haptics: &Rc<flui_platform::testing::FakeHaptics>,
) -> flui_platform::testing::MockWindow<flui_platform::testing::mock_window::Over> {
    flui_platform::testing::MockWindow::over(
        flui_native::headless_platform()
            .open_window(
                flui_platform::WindowOptions::default(),
                flui_testing::window_handler::RecordingWindowHandler::new(),
            )
            .expect("window"),
    )
    .with_gesture_geometry(Ok(None))
    .with_haptics(Rc::clone(haptics) as Rc<dyn flui_platform::haptics::PlatformHaptics>)
}

struct Diagnostics;
impl tracing::Subscriber for Diagnostics {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        if *event.metadata().level() == tracing::Level::WARN {
            invoke(&DIAGNOSTIC);
        }
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

#[derive(Clone, StatelessView)]
struct Reader(Rc<RefCell<Vec<(TextSizing, bool)>>>);
impl StatelessView for Reader {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let media = flui_view::environment::MediaQuery::of(ctx);
        self.0
            .borrow_mut()
            .push((media.text_sizing.clone(), media.high_contrast));
        flui_widgets::ColoredBox::new(flui_painting::styling::Color::RED)
    }
}

pub(crate) fn newer_geometry_publication_survives_query_and_diagnostic_reentry() {
    use crate::{presentation::PresentationWindow, runtime_services::RuntimeHostServices};
    use flui_interaction::{
        events::PointerKind,
        testing::input::{pointer_down, pointer_move, pointer_up},
    };
    let geometry = |slop| {
        Some(
            GestureGeometry::new(DevicePixelRatio::ONE)
                .with_touch_slop(Distance::try_new(slop).expect("slop")),
        )
    };
    for (in_query, panics) in [(true, false), (true, true), (false, false), (false, true)] {
        // A query reads its answer, then runs the callback the test left in `QUERY` and fails
        // when armed.
        let panic_query = Rc::new(Cell::new(false));
        let window = Rc::new(
            flui_platform::testing::MockWindow::over(
                flui_native::headless_platform()
                    .open_window(
                        flui_platform::WindowOptions::default(),
                        flui_testing::window_handler::RecordingWindowHandler::new(),
                    )
                    .expect("window"),
            )
            .with_gesture_geometry(Ok(geometry(10.0)))
            .with_observer({
                let panic_query = Rc::clone(&panic_query);
                move |call| {
                    if matches!(call, flui_platform::testing::WindowCall::GestureGeometry) {
                        let panic = panic_query.replace(false);
                        invoke(&QUERY);
                        assert!(!panic, "native query failure");
                    }
                }
            }),
        );
        let clock = ManualClock::new();
        let mut runtime = Rc::new(
            UiRuntime::try_new(
                PresentationWindow::new(window.clone(), None),
                1.0,
                RuntimeHostServices::new(
                    Arc::new(|| {}),
                    Arc::new(AtomicBool::new(false)),
                    &flui_painting::FontCollection::new(),
                    flui_scheduler::ClockSource::Manual(clock.clone()),
                ),
            )
            .expect("runtime"),
        );
        let observed = Rc::new(RefCell::new(Vec::new()));
        let taps = Rc::new(Cell::new(0));
        let output = Rc::clone(&taps);
        let holds = Rc::new(Cell::new(0));
        let held = Rc::clone(&holds);
        runtime
            .attach_root_widget(
                &flui_widgets::GestureDetector::new()
                    .on_tap(move |_| output.set(output.get() + 1))
                    .on_long_press(move |_| held.set(held.get() + 1))
                    .child(Reader(Rc::clone(&observed))),
            )
            .expect("root");
        let replacement = Rc::clone(&runtime);
        let next_window = Rc::clone(&window);
        let next_clock = clock.clone();
        let callback = Box::new(move || {
            next_window.set_gesture_geometry(Ok(geometry(2.0)));
            let values = SystemPreferences::default()
                .with_text_scale(3.0)
                .expect("scale")
                .with_high_contrast(true)
                .with_gestures(
                    GesturePreferences::default()
                        .with_long_press_timeout(Duration::from_millis(200)),
                );
            publish(
                replacement.presentations.primary(),
                &values,
                MonotonicClock::now(&next_clock),
            );
            assert!(in_query || !panics, "diagnostic failure");
        }) as Box<dyn FnOnce()>;
        if in_query {
            QUERY.with(|slot| *slot.borrow_mut() = Some(callback));
            panic_query.set(panics);
        } else {
            window.set_gesture_geometry(Err(PreferenceQueryError::Unsupported(
                flui_platform::Unsupported::new(flui_platform::UnsupportedReason::Unavailable),
            )));
            DIAGNOSTIC.with(|slot| *slot.borrow_mut() = Some(callback));
        }
        let old = SystemPreferences::default()
            .with_text_scale(1.5)
            .expect("scale");
        let result = tracing::subscriber::with_default(Diagnostics, || {
            catch_unwind(AssertUnwindSafe(|| {
                publish(
                    runtime.presentations.primary(),
                    &old,
                    MonotonicClock::now(&clock),
                );
            }))
        });
        if panics {
            let failure = result.expect_err("preserve boundary failure");
            assert_eq!(
                failure.downcast_ref::<&str>(),
                Some(&if in_query {
                    "native query failure"
                } else {
                    "diagnostic failure"
                })
            );
        } else {
            result.expect("healthy replacement");
        }
        QUERY.with(|slot| assert!(slot.borrow().is_none()));
        DIAGNOSTIC.with(|slot| assert!(slot.borrow().is_none()));
        let runtime = Rc::get_mut(&mut runtime).expect("callback released replacement owner");
        let mut sink = crate::testing::ScriptedSink::always_presents();
        let _ = runtime.pump(
            &mut crate::pump::SampledClock(MonotonicClock::now(&clock)),
            &mut sink,
        );
        assert_eq!(
            observed.borrow().last(),
            Some(&(TextSizing::linear(3.0).expect("valid scale"), true)),
            "stale query/diagnostic continuation must not overwrite the new inherited publication"
        );
        for event in [
            pointer_down(Offset::new(40.0, 40.0), PointerKind::Touch).expect("down"),
            pointer_move(Offset::new(45.0, 40.0), PointerKind::Touch).expect("move"),
            pointer_up(Offset::new(45.0, 40.0), PointerKind::Touch).expect("up"),
        ] {
            runtime.enter(|runtime| {
                runtime.handle_input_addressed(
                    runtime.presentations.primary().id(),
                    flui_platform::PlatformInput::Pointer(event),
                )
            });
        }
        assert_eq!(
            taps.get(),
            0,
            "new admission must retain the newer native2 geometry"
        );
        runtime.enter(|runtime| {
            runtime.handle_input_addressed(
                runtime.presentations.primary().id(),
                flui_platform::PlatformInput::Pointer(
                    pointer_down(Offset::new(40.0, 40.0), PointerKind::Touch)
                        .expect("stationary down"),
                ),
            )
        });
        clock.advance(Duration::from_millis(250));
        let _ = runtime.pump(
            &mut crate::pump::SampledClock(MonotonicClock::now(&clock)),
            &mut sink,
        );
        assert_eq!(
            holds.get(),
            1,
            "fresh hold uses newer200ms timing through reentrant replacement"
        );
        runtime.enter(|runtime| {
            runtime.handle_input_addressed(
                runtime.presentations.primary().id(),
                flui_platform::PlatformInput::Pointer(
                    pointer_up(Offset::new(40.0, 40.0), PointerKind::Touch).expect("stationary up"),
                ),
            )
        });
        assert!(
            runtime.next_wake().is_none(),
            "old failure cannot restore acknowledged retry debt"
        );
        publish(
            runtime.presentations.primary(),
            &SystemPreferences::default(),
            MonotonicClock::now(&clock),
        );
        let _ = runtime.pump(
            &mut crate::pump::SampledClock(MonotonicClock::now(&clock)),
            &mut sink,
        );
        assert_eq!(
            observed.borrow().last(),
            Some(&(TextSizing::linear(1.0).expect("valid scale"), false)),
            "the next healthy publication still reaches its mounted consumer"
        );
    }
}

/// An observed "off" suppresses both tiers, immediate and frame-aligned,
/// before they reach the backend; unobserved and "on" play them, and each
/// accepted revision decides the next request (ADR-0212 §1).
pub(crate) fn haptics_preference_suppresses_both_tiers() {
    use flui_platform::HapticFeedback;
    use flui_platform::haptics::{HapticOutcome, HapticPattern, HapticRequest, HapticTiming};
    use flui_platform::testing::FakeHaptics;
    let haptics = Rc::new(FakeHaptics::new());
    let window = Rc::new(haptic_window(&haptics));
    let runtime = UiRuntime::try_new(
        crate::presentation::PresentationWindow::new(window.clone(), None),
        1.0,
        crate::runtime_services::RuntimeHostServices::new(
            Arc::new(|| {}),
            Arc::new(AtomicBool::new(false)),
            &flui_painting::FontCollection::new(),
            flui_scheduler::ClockSource::Platform,
        ),
    )
    .expect("runtime");
    let origin = Rc::new(());
    let mut revision = 0;
    let mut accept = |values: SystemPreferences| {
        revision += 1;
        runtime.apply_preferences(crate::owner::SystemPreferencesSnapshot {
            origin: Rc::clone(&origin),
            revision,
            values: Arc::new(values),
        });
    };
    let pattern = HapticPattern::builder()
        .transient(std::time::Duration::ZERO, 1.0, 1.0)
        .build()
        .expect("valid");
    let handle = runtime.haptics();
    let now = HapticRequest::new(HapticTiming::Immediate);
    let frame = HapticRequest::new(HapticTiming::FramePresented);
    // Each round requests both tiers at both timings.
    let round = || {
        [
            handle.perform(HapticFeedback::LightImpact, now),
            handle.play(&pattern, HapticFeedback::LightImpact, now),
            handle.perform(HapticFeedback::LightImpact, frame),
            handle.play(&pattern, HapticFeedback::LightImpact, frame),
        ]
    };
    let played = |outcomes: [HapticOutcome; 4]| {
        outcomes
            .iter()
            .all(|outcome| matches!(outcome, HapticOutcome::Submitted | HapticOutcome::Queued(_)))
    };
    let suppressed =
        |outcomes: [HapticOutcome; 4]| outcomes.iter().all(|o| *o == HapticOutcome::Suppressed);
    assert!(played(round()), "no snapshot yet: unobserved plays");
    for (observed, plays) in [(None, true), (Some(true), true), (Some(false), false)] {
        let values = observed.map_or_else(SystemPreferences::default, |enabled| {
            SystemPreferences::default().with_haptics(enabled)
        });
        accept(values);
        let before = haptics.calls().len();
        let outcomes = round();
        if plays {
            assert!(played(outcomes), "observed {observed:?}: {outcomes:?}");
        } else {
            assert!(suppressed(outcomes), "observed {observed:?}: {outcomes:?}");
            assert_eq!(
                haptics.calls().len(),
                before,
                "a suppressed request never reaches the backend"
            );
        }
    }
    accept(SystemPreferences::default());
    assert!(played(round()), "a later unobserved revision plays again");
    // The runtime reaches the window weakly; the test owns it until here.
    drop(window);
}

/// A frame-aligned request plays only with a frame that reached `present()`
/// (ADR-0210 §4). `NotShown` never reached the screen; `NoPresent` found no
/// damage, so the screen kept the previous frame and the change the request
/// confirms never showed. Both leave the request to its deadline, where it
/// resolves `Suppressed` without reaching the backend.
pub(crate) fn frame_aligned_haptics_play_only_with_a_presented_frame() {
    use crate::{presentation::PresentationWindow, runtime_services::RuntimeHostServices};
    use crate::{sink::SubmitVerdict, testing::ScriptedSink};
    use flui_platform::HapticFeedback;
    use flui_platform::haptics::{HapticOutcome, HapticRequest, HapticTiming};
    use flui_platform::testing::FakeHaptics;
    for verdict in [
        SubmitVerdict::Presented,
        SubmitVerdict::NotShown,
        SubmitVerdict::NoPresent,
    ] {
        let haptics = Rc::new(FakeHaptics::new());
        let window = Rc::new(haptic_window(&haptics));
        let clock = ManualClock::new();
        let mut runtime = UiRuntime::try_new(
            PresentationWindow::new(window.clone(), None),
            1.0,
            RuntimeHostServices::new(
                Arc::new(|| {}),
                Arc::new(AtomicBool::new(false)),
                &flui_painting::FontCollection::new(),
                flui_scheduler::ClockSource::Manual(clock.clone()),
            ),
        )
        .expect("runtime");
        runtime
            .attach_root_widget(&flui_widgets::SizedBox::square(20.0))
            .expect("root");
        let handle = runtime.haptics();
        let delivered = Rc::new(RefCell::new(Vec::new()));
        let sink_of = Rc::clone(&delivered);
        let _observer = handle.observe(move |ticket, outcome| {
            sink_of.borrow_mut().push((ticket, outcome));
        });
        // Queued before the first frame, which paints the root.
        let HapticOutcome::Queued(ticket) = handle.perform(
            HapticFeedback::DragLift,
            HapticRequest::new(HapticTiming::FramePresented),
        ) else {
            panic!("{verdict:?}: a frame-aligned request queues");
        };
        let mut sink = ScriptedSink::new(move |_, _| verdict);
        let pump = |runtime: &mut UiRuntime, sink: &mut ScriptedSink| {
            let _ = runtime.pump(
                &mut crate::pump::SampledClock(MonotonicClock::now(&clock)),
                sink,
            );
        };
        pump(&mut runtime, &mut sink);
        assert!(
            sink.submit_calls > 0,
            "{verdict:?}: the first frame painted"
        );
        let presented = verdict == SubmitVerdict::Presented;
        assert_eq!(
            haptics.feedback(),
            if presented {
                vec![HapticFeedback::DragLift]
            } else {
                Vec::new()
            },
            "{verdict:?}: only a presented frame plays the request"
        );
        // Past any deadline: the request has resolved and been delivered.
        clock.advance(Duration::from_secs(1));
        pump(&mut runtime, &mut sink);
        pump(&mut runtime, &mut sink);
        let expected = if presented {
            HapticOutcome::Submitted
        } else {
            HapticOutcome::Suppressed
        };
        assert_eq!(*delivered.borrow(), [(ticket, expected)], "{verdict:?}");
        if !presented {
            assert_eq!(haptics.calls(), [], "{verdict:?}: never played late");
        }
        drop(runtime);
        drop(window);
    }
}

/// A revision no newer than the accepted one is dropped whole: its values reach
/// neither the runtime's snapshot nor the inherited data a mounted consumer
/// reads, and a newer revision after it still applies.
pub(crate) fn an_older_or_repeated_preference_revision_is_ignored() {
    let origin = Rc::new(());
    let scaled = |scale: f64, contrast: bool| {
        SystemPreferences::default()
            .with_text_scale(scale)
            .expect("valid scale")
            .with_high_contrast(contrast)
    };
    let mut runtime = UiRuntime::for_test();
    let observed = Rc::new(RefCell::new(Vec::new()));
    runtime
        .attach_root_widget(&Reader(Rc::clone(&observed)))
        .expect("root");
    let mut sink = crate::testing::ScriptedSink::always_presents();
    for (revision, offered, label, shown, accepted) in [
        (2, scaled(2.0, true), "the first revision", (2.0, true), 2),
        (1, scaled(3.0, false), "an older revision", (2.0, true), 2),
        (
            2,
            scaled(3.0, false),
            "the accepted revision again",
            (2.0, true),
            2,
        ),
        (3, scaled(3.0, false), "a newer revision", (3.0, false), 3),
    ] {
        runtime.apply_preferences(SystemPreferencesSnapshot {
            origin: Rc::clone(&origin),
            revision,
            values: Arc::new(offered),
        });
        let _ = runtime.pump(
            &mut crate::pump::SampledClock(web_time::Instant::now()),
            &mut sink,
        );
        assert_eq!(
            observed.borrow().last(),
            Some(&(TextSizing::linear(shown.0).expect("valid scale"), shown.1)),
            "{label} (revision {revision}) changed what a mounted consumer reads"
        );
        let current = runtime.preferences.borrow();
        let current = current.as_ref().expect("an accepted snapshot");
        assert_eq!(
            (current.revision, current.values.text_scale()),
            (accepted, Some(shown.0)),
            "{label} (revision {revision}) changed the accepted snapshot"
        );
    }
}

/// A presentation outlives the window it was made on where a host drops the window first, and is
/// never given another: its geometry query is settled, so no retry falls due in a runtime that
/// has nothing to do.
///
/// Red-check: leave the obligation where it stands.
/// ```diff
/// src/ui_runtime/preferences.rs
/// -            Some(None) => state.pending = None,
/// +            Some(None) => {}
/// ```
#[test]
fn a_presentation_whose_window_is_gone_owes_no_geometry_retry() {
    let clock = ManualClock::new();
    let runtime = UiRuntime::for_test_on_manual_clock(&clock);
    let presentation = runtime.presentations.primary();
    assert!(
        presentation.with_window(|_| ()).is_none(),
        "the runtime alone keeps no window"
    );
    assert_eq!(presentation.gesture_geometry.borrow().next_wake(), None);

    clock.advance(Duration::from_secs(1));
    assert!(!runtime.has_pending_due_work());
}

/// A window lost while a failed query waits for its retry: that retry finds it gone and is the
/// last.
///
/// Red-check: leave the obligation where it stands.
/// ```diff
/// src/ui_runtime/preferences.rs
/// -            Some(None) => state.pending = None,
/// +            Some(None) => {}
/// ```
#[test]
fn a_window_lost_before_its_geometry_retry_ends_the_retries() {
    let clock = ManualClock::new();
    let window = Rc::new(
        flui_platform::testing::MockWindow::new().with_gesture_geometry(Err(
            flui_platform::PreferenceQueryError::failed(
                "the test's window has no answer".to_owned(),
            ),
        )),
    );
    let runtime = UiRuntime::for_test_on(
        Rc::clone(&window) as Rc<_>,
        flui_scheduler::ClockSource::Manual(clock.clone()),
    );
    let presentation = runtime.presentations.primary();
    assert_eq!(
        presentation.gesture_geometry.borrow().next_wake(),
        Some(clock.now() + Duration::from_millis(100)),
        "a window that failed is asked again"
    );

    drop(window);
    clock.advance(Duration::from_millis(100));
    assert!(runtime.has_pending_due_work());
    let _ = runtime.drain_owner_inbox();
    assert_eq!(presentation.gesture_geometry.borrow().next_wake(), None);
    assert!(!runtime.has_pending_due_work());
}
