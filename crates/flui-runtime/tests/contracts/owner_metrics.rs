use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::{
    PresentationAddress,
    geometry::{DevicePixelRatio, EdgeInsets, Size},
};
use flui_painting::TextSizing;
use flui_runtime::owner::{OwnerEffects, OwnerHost, WindowObservation};
use flui_runtime::sink::{FrameSink, SubmitVerdict};
use flui_runtime::ui_runtime::UiRuntime;

use crate::HostInputExt as _;
use flui_view::prelude::*;
use flui_widgets::MotionBuilder;
use flui_widgets::ScrollView;

/// A straight run no track states, so it stays an animation of the vsync.
#[derive(Debug)]
struct Straight;

impl flui_animation::Curve for Straight {
    fn transform(&self, t: f64) -> f64 {
        t
    }
}

type ObservedMetrics = Rc<RefCell<Vec<(Size<f64>, f64)>>>;

#[derive(Clone, StatelessView)]
struct OpacityTarget(Rc<Cell<f64>>);

impl StatelessView for OpacityTarget {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        flui_widgets::AnimatedOpacity::new(self.0.get())
            .child(flui_widgets::ColoredBox::new(
                flui_painting::styling::Color::rgb(255, 0, 0),
            ))
            .duration(std::time::Duration::from_secs(1))
            .curve(Straight)
    }
}

#[derive(Default)]
struct OpacitySceneSink {
    alpha: Option<f64>,
}

impl FrameSink for OpacitySceneSink {
    fn surface_size(&mut self) -> (u32, u32) {
        (800, 600)
    }

    fn submit(
        &mut self,
        _epoch: flui_foundation::FrameEpoch,
        scene: flui_layer::ScenePublication,
    ) -> SubmitVerdict {
        let tree = scene.scene.flatten();
        self.alpha = tree.iter().find_map(|(_, node)| {
            if let flui_layer::Layer::Opacity(layer) = node.layer() {
                Some(layer.alpha())
            } else {
                None
            }
        });
        SubmitVerdict::Presented
    }
}

#[test]
fn implicit_opacity_settles_under_reduce() {
    use flui_animation::MotionOverride;
    use flui_foundation::{ManualClock, MonotonicClock};
    use flui_runtime::ui_runtime::RuntimeHostServices;
    use std::{
        sync::{Arc, atomic::AtomicBool},
        time::Duration,
    };

    fn frame(
        runtime: &mut UiRuntime,
        clock: &ManualClock,
        sink: &mut OpacitySceneSink,
        millis: u64,
    ) {
        clock.advance(Duration::from_millis(millis));
        let _ = runtime.pump(&mut flui_runtime::pump::SampledClock(clock.now()), sink);
    }

    for preference in [MotionOverride::Full, MotionOverride::Reduce] {
        let clock = ManualClock::new();
        let mut runtime = UiRuntime::try_new(
            crate::owner_publication::window(),
            1.0,
            RuntimeHostServices::new(
                Arc::new(|| {}),
                Arc::new(AtomicBool::new(false)),
                &flui_painting::FontCollection::new(),
                flui_scheduler::ClockSource::Manual(clock.clone()),
            ),
        )
        .expect("opacity runtime");
        let target = Rc::new(Cell::new(0.2));
        runtime
            .attach_root_widget(&OpacityTarget(Rc::clone(&target)))
            .expect("opacity root");
        let mut sink = OpacitySceneSink::default();
        frame(&mut runtime, &clock, &mut sink, 16);
        assert_eq!(sink.alpha, Some(0.2));
        target.set(0.8);
        runtime.enter(|runtime| {
            runtime
                .widgets()
                .perform_reassemble(flui_view::dev_reload::ReassembleImage::Kept);
        });
        frame(&mut runtime, &clock, &mut sink, 16);
        frame(&mut runtime, &clock, &mut sink, 16);
        frame(&mut runtime, &clock, &mut sink, 400);
        let moving = sink.alpha.expect("painted opacity");
        assert!(moving > 0.2 && moving < 0.8);
        runtime.set_motion_override(preference);
        assert_eq!(sink.alpha, Some(moving), "publication waits for the frame");
        frame(&mut runtime, &clock, &mut sink, 16);
        if preference == MotionOverride::Reduce {
            assert_eq!(
                sink.alpha,
                Some(0.8),
                "the next painted scene reaches the authored endpoint"
            );
            assert!(!runtime.vsync().has_running());
        } else {
            assert!(sink.alpha.expect("moving opacity") > moving);
            assert!(sink.alpha.expect("moving opacity") < 0.8);
            assert!(runtime.vsync().has_running());
        }
    }
}

#[derive(Clone, StatelessView)]
struct MotionReader(Rc<RefCell<Vec<flui_animation::MotionPolicy>>>);

impl StatelessView for MotionReader {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        self.0.borrow_mut().push(
            flui_view::environment::MediaQuery::motion_of(ctx).expect("runtime motion policy"),
        );
        flui_widgets::SizedBox::square(20.0)
    }
}

#[test]
fn system_motion_change_reaches_media_query_and_the_clock() {
    use flui_animation::{Animation, AnimationBehavior, AnimationController, MotionPolicy};
    use flui_foundation::{ManualClock, MonotonicClock};
    use flui_platform::{MotionPreference, SystemPreferences};
    use flui_runtime::ui_runtime::RuntimeHostServices;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };
    use std::time::Duration;

    let owner = OwnerHost::new();
    let clock = ManualClock::new();
    let wakes = Arc::new(AtomicUsize::new(0));
    let recorded_wakes = Arc::clone(&wakes);
    let runtime = UiRuntime::try_new(
        crate::owner_publication::window(),
        1.0,
        RuntimeHostServices::new(
            Arc::new(move || {
                recorded_wakes.fetch_add(1, Ordering::SeqCst);
            }),
            Arc::new(AtomicBool::new(false)),
            &flui_painting::FontCollection::new(),
            flui_scheduler::ClockSource::Manual(clock.clone()),
        ),
    )
    .expect("motion runtime");
    let observed = Rc::new(RefCell::new(Vec::new()));
    runtime
        .attach_root_widget(&MotionReader(Rc::clone(&observed)))
        .expect("motion reader");
    let normal =
        AnimationController::builder(Duration::from_secs(1)).build_on(Some(&runtime.vsync()));
    let preserve = AnimationController::builder(Duration::from_secs(1))
        .behavior(AnimationBehavior::Preserve)
        .build_on(Some(&runtime.vsync()));
    normal.controller().forward().expect("normal run");
    preserve.controller().forward().expect("preserved run");
    let address = owner
        .publication(owner.prepare_runtime(runtime))
        .expect("publish")
        .commit();
    let size = Rc::new(Cell::new((800, 600)));
    let effects = Effects {
        address,
        sink: RefCell::new(Sink {
            size: Rc::clone(&size),
            submitted: 0,
            paragraphs: Vec::new(),
        }),
        size,
        frame_time: Cell::new(clock.now()),
        trace: RefCell::default(),
        expects_present: Cell::new(None),
        owner: owner.clone(),
        burst: Cell::new(false),
        native_sizes: RefCell::default(),
        fail_resize: Cell::new(false),
        fail_tail: Cell::new(false),
        geometry_gate: RefCell::new(None),
        accepted_at_turn_end: RefCell::default(),
    };
    let frame = owner.frame_dispatcher(address).expect("frame");
    owner
        .update_preferences(
            SystemPreferences::default()
                .with_motion(MotionPreference::from_duration_scale(2.0).expect("scale")),
            &effects,
        )
        .expect("scaled motion");
    frame.deliver(crate::VSYNC, &effects).expect("anchor frame");
    effects
        .frame_time
        .set(effects.frame_time.get() + Duration::from_millis(384));
    frame.deliver(crate::VSYNC, &effects).expect("scaled frame");
    assert!((normal.controller().value() - 0.2).abs() < 1e-9);
    assert!((preserve.controller().value() - 0.4).abs() < 1e-9);
    let before = observed.borrow().len();
    wakes.store(0, Ordering::SeqCst);
    let reduced = SystemPreferences::default().with_motion(MotionPreference::Reduce);
    owner
        .update_preferences(reduced.clone(), &effects)
        .expect("reduce motion");
    assert!(
        wakes.load(Ordering::SeqCst) > 0,
        "policy change wakes the parked host"
    );
    assert_eq!(
        normal.controller().value(),
        0.2,
        "publication does not sample user animation"
    );
    frame
        .deliver(crate::VSYNC, &effects)
        .expect("reduced frame");
    assert_eq!(normal.controller().value(), 1.0);
    assert!((preserve.controller().value() - 0.416).abs() < 1e-9);
    assert_eq!(observed.borrow().len(), before + 1);
    assert_eq!(observed.borrow().last(), Some(&MotionPolicy::Reduce));
    wakes.store(0, Ordering::SeqCst);
    owner
        .update_preferences(reduced, &effects)
        .expect("duplicate preference");
    assert_eq!(wakes.load(Ordering::SeqCst), 0);
    frame
        .deliver(crate::VSYNC, &effects)
        .expect("duplicate frame");
    assert_eq!(
        observed.borrow().len(),
        before + 1,
        "no inherited republish for a duplicate"
    );
    for (preference, expected) in [
        (
            flui_animation::MotionOverride::FollowSystem,
            MotionPolicy::Reduce,
        ),
        (flui_animation::MotionOverride::Reduce, MotionPolicy::Reduce),
        (flui_animation::MotionOverride::Full, MotionPolicy::Full),
    ] {
        let mut late = UiRuntime::try_new(
            crate::owner_publication::window(),
            1.0,
            RuntimeHostServices::new(
                Arc::new(|| {}),
                Arc::new(AtomicBool::new(false)),
                &flui_painting::FontCollection::new(),
                flui_scheduler::ClockSource::Manual(clock.clone()),
            )
            .with_preferences(
                owner
                    .preferences()
                    .expect("host source")
                    .expect("accepted preference"),
            ),
        )
        .expect("late runtime");
        late.set_motion_override(preference);
        let late_observed = Rc::new(RefCell::new(Vec::new()));
        late.attach_root_widget(&MotionReader(Rc::clone(&late_observed)))
            .expect("late root");
        let _ = late.pump(
            &mut flui_runtime::pump::SampledClock(clock.now() + Duration::from_millis(16)),
            &mut *effects.sink.borrow_mut(),
        );
        assert_eq!(
            late_observed.borrow().last(),
            Some(&expected),
            "first root honors the application override"
        );
        let sibling = late
            .presentation_factory()
            .assemble(crate::owner_publication::window())
            .expect("assemble sibling");
        let sibling = late.install_presentation(sibling);
        late.attach_root_widget_to(sibling, &MotionReader(Rc::clone(&late_observed)))
            .expect("late sibling root");
        let _ = late.pump(
            &mut flui_runtime::pump::SampledClock(clock.now() + Duration::from_millis(32)),
            &mut *effects.sink.borrow_mut(),
        );
        assert_eq!(
            late_observed.borrow().last(),
            Some(&expected),
            "later presentations inherit the runtime override"
        );
    }
    owner.shutdown(&effects);
}

#[derive(Clone, StatelessView)]
struct PreferenceReader(Rc<RefCell<Vec<TextSizing>>>);

impl StatelessView for PreferenceReader {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let sizing = flui_view::environment::MediaQuery::text_sizing_of(ctx)
            .expect("runtime root preference");
        self.0.borrow_mut().push(sizing);
        flui_widgets::Text::new("Preference")
    }
}

#[derive(Clone, StatelessView)]
struct ContrastReader(Rc<RefCell<Vec<bool>>>);

impl StatelessView for ContrastReader {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        self.0.borrow_mut().push(
            flui_view::environment::MediaQuery::high_contrast_of(ctx)
                .expect("runtime root contrast"),
        );
        flui_widgets::SizedBox::square(10.0)
    }
}

#[derive(Clone, StatelessView)]
struct MetricsReader {
    observed: ObservedMetrics,
    contrast: Rc<RefCell<Vec<bool>>>,
    text_scale: Rc<RefCell<Vec<TextSizing>>>,
    owner: OwnerHost,
    brightness: Rc<RefCell<Vec<flui_platform::Brightness>>>,
    padding: Rc<RefCell<Vec<EdgeInsets>>>,
}

impl StatelessView for MetricsReader {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        assert_eq!(
            self.owner.phase(),
            Ok(Some(flui_scheduler::SchedulerPhase::Frame))
        );
        assert_eq!(
            self.owner.next_wake(),
            Err(flui_runtime::owner::DispatchError::Busy)
        );
        let ids = self
            .owner
            .runtime_ids()
            .expect("membership while frame is leased");
        assert_eq!(ids.len(), 1);
        let status = self
            .owner
            .runtime_status(ids[0])
            .expect("active runtime status");
        assert_eq!(status.phase, flui_scheduler::SchedulerPhase::Frame);
        let media = flui_view::environment::MediaQuery::of(ctx);
        self.contrast.borrow_mut().push(media.high_contrast);
        self.text_scale.borrow_mut().push(media.text_sizing.clone());
        self.brightness.borrow_mut().push(media.platform_brightness);
        self.padding.borrow_mut().push(media.padding());
        self.observed
            .borrow_mut()
            .push((media.size, media.device_pixel_ratio));
        flui_widgets::SizedBox::new(media.size.width, media.size.height)
    }
}

struct Sink {
    size: Rc<Cell<(u32, u32)>>,
    submitted: usize,
    paragraphs: Vec<std::sync::Arc<flui_painting::ShapedParagraph>>,
}

impl FrameSink for Sink {
    fn surface_size(&mut self) -> (u32, u32) {
        self.size.get()
    }
    fn submit(
        &mut self,
        _epoch: flui_foundation::FrameEpoch,
        scene: flui_layer::ScenePublication,
    ) -> SubmitVerdict {
        let tree = scene.scene.flatten();
        self.paragraphs.clear();
        for (_, node) in tree.iter() {
            if let flui_layer::Layer::Picture(picture) = node.layer() {
                for command in picture.picture() {
                    if let flui_painting::DrawOp::Paragraph { paragraph, .. } = &command.op {
                        self.paragraphs.push(std::sync::Arc::clone(paragraph));
                    }
                }
            }
        }
        self.submitted += 1;
        SubmitVerdict::Presented
    }
}

struct Effects {
    address: PresentationAddress,
    sink: RefCell<Sink>,
    size: Rc<Cell<(u32, u32)>>,
    frame_time: Cell<web_time::Instant>,
    trace: RefCell<Vec<&'static str>>,
    expects_present: Cell<Option<bool>>,
    owner: OwnerHost,
    burst: Cell<bool>,
    native_sizes: RefCell<Vec<(Size<f64>, f64)>>,
    fail_resize: Cell<bool>,
    fail_tail: Cell<bool>,
    geometry_gate: RefCell<Option<flui_foundation::ManualClock>>,
    /// At the end of each owner turn, whether the host had accepted any preferences.
    accepted_at_turn_end: RefCell<Vec<bool>>,
}

impl Effects {
    /// The effects of an 800×600 presentation at `address` that expects
    /// nothing in particular of its frames.
    fn new(address: PresentationAddress, owner: &OwnerHost) -> Self {
        let size = Rc::new(Cell::new((800, 600)));
        Self {
            address,
            sink: RefCell::new(Sink {
                size: Rc::clone(&size),
                submitted: 0,
                paragraphs: Vec::new(),
            }),
            size,
            frame_time: Cell::new(web_time::Instant::now()),
            trace: RefCell::default(),
            expects_present: Cell::new(None),
            owner: owner.clone(),
            burst: Cell::new(false),
            native_sizes: RefCell::default(),
            fail_resize: Cell::new(false),
            fail_tail: Cell::new(false),
            geometry_gate: RefCell::new(None),
            accepted_at_turn_end: RefCell::default(),
        }
    }
}

/// System preferences with only a text scale.
fn text_scale(scale: f64) -> flui_platform::SystemPreferences {
    flui_platform::SystemPreferences::default()
        .with_text_scale(scale)
        .expect("valid scale")
}

/// A published runtime whose root reads its text sizing, after its first frame.
fn preference_recipient(owner: &OwnerHost) -> (Effects, Rc<RefCell<Vec<TextSizing>>>) {
    let runtime = crate::owner_publication::runtime();
    let observed = Rc::default();
    runtime
        .attach_root_widget(&PreferenceReader(Rc::clone(&observed)))
        .expect("mount preference consumer");
    let address = owner
        .publication(owner.prepare_runtime(runtime))
        .expect("publish recipient")
        .commit();
    let effects = Effects::new(address, owner);
    owner
        .frame_dispatcher(address)
        .expect("recipient frame")
        .deliver(crate::VSYNC, &effects)
        .expect("initial consumer frame");
    (effects, observed)
}

impl OwnerEffects for Effects {
    fn finish_install(
        &self,
        _: flui_foundation::PresentationAddress,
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
    fn frame(&self, address: PresentationAddress, runtime: &mut UiRuntime) {
        assert_eq!(address, self.address);
        self.trace.borrow_mut().push("frame");
        let gate = self.geometry_gate.borrow_mut().take();
        if let Some(clock) = gate {
            // Match a native runner's before-gate drain followed by a frame,
            // with deliberately slow host work between the two entrypoints.
            runtime.drain_owner_inbox();
            clock.advance(std::time::Duration::from_secs(2));
            self.frame_time.set(
                flui_foundation::MonotonicClock::now(&clock)
                    .checked_sub(std::time::Duration::from_millis(16))
                    .expect("advanced frame clock"),
            );
        }
        let now = self.frame_time.get() + std::time::Duration::from_millis(16);
        self.frame_time.set(now);
        let presented = runtime
            .pump(
                &mut flui_runtime::pump::SampledClock(now),
                &mut *self.sink.borrow_mut(),
            )
            .presented();
        if let Some(expected) = self.expects_present.get() {
            assert_eq!(presented, expected);
        }
        if self.burst.replace(false) {
            let target = self.owner.presentation_dispatcher(address).expect("window");
            let frame = self.owner.frame_dispatcher(address).expect("frame");
            for (width, brightness, text_scale) in [
                (200.0, flui_platform::Brightness::Dark, 2.0),
                (400.0, flui_platform::Brightness::Light, 1.0),
            ] {
                self.owner
                    .update_preferences(
                        flui_platform::SystemPreferences::default()
                            .with_text_scale(text_scale)
                            .expect("valid preference"),
                        self,
                    )
                    .expect("queued preferences");
                for observation in [
                    WindowObservation::Metrics(crate::window_metrics(width - 10.0, 100.0, 1.5)),
                    WindowObservation::Brightness(brightness),
                    WindowObservation::Metrics(crate::window_metrics(width, 100.0, 2.0)),
                ] {
                    target.observe(observation, self).expect("queued state");
                }
                frame
                    .deliver(crate::VSYNC, self)
                    .expect("frame observes this segment");
            }
        }
    }
    fn commit_install(
        &self,
        _: flui_runtime::owner::InstallToken,
        _: flui_runtime::owner::RecoveryState,
    ) -> Option<flui_runtime::owner::InstallInitialization> {
        panic!("no pending install");
    }
    fn retire_host(
        &self,
        _: &[flui_foundation::PresentationAddress],
        _: flui_runtime::owner::RecoveryState,
    ) {
    }
    fn cancel_install(
        &self,
        _: flui_runtime::owner::InstallToken,
        _: flui_runtime::owner::RecoveryState,
    ) {
        panic!("no pending install");
    }
    fn resize_surface(
        &self,
        address: PresentationAddress,
        metrics: flui_foundation::geometry::WindowMetrics,
    ) {
        assert_eq!(address, self.address);
        assert!(!self.fail_resize.replace(false), "native resize failure");
        self.native_sizes
            .borrow_mut()
            .push((metrics.logical(), metrics.scale().get()));
        self.trace.borrow_mut().push("native resize");
        let physical = metrics.physical();
        self.size.set((
            physical.width.unsigned_abs(),
            physical.height.unsigned_abs(),
        ));
    }
    fn retire_presentation(&self, _: PresentationAddress, _: Option<PresentationAddress>) {}
    fn after_turn(&self, _: flui_runtime::owner::RecoveryState) {
        self.accepted_at_turn_end
            .borrow_mut()
            .push(matches!(self.owner.preferences(), Ok(Some(_))));
        assert!(!self.fail_tail.replace(false), "owner completion failure");
    }
    fn request_continuation(&self) -> bool {
        true
    }
}

fn initial_inherited_scale_matches_the_renderer() {
    use flui_runtime::ui_runtime::RuntimeHostServices;
    use std::sync::{Arc, atomic::AtomicBool};

    #[derive(Clone, StatelessView)]
    struct Reader(Rc<Cell<f64>>);
    impl StatelessView for Reader {
        fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
            self.0
                .set(flui_view::environment::MediaQuery::of(ctx).device_pixel_ratio);
            flui_widgets::SizedBox::new(20.0, 20.0)
        }
    }
    let fonts = flui_painting::FontCollection::new();
    let services = || {
        RuntimeHostServices::new(
            Arc::new(|| {}),
            Arc::new(AtomicBool::new(false)),
            &fonts,
            flui_scheduler::ClockSource::Platform,
        )
    };
    // A ratio outside the range a screen can have builds no runtime: the
    // type's own check refuses it, typed.
    for refused in [0.0, -1.0, f64::NAN, f64::INFINITY, 64.0, 1.0 / 64.0] {
        assert!(
            matches!(
                UiRuntime::try_new(crate::owner_publication::window(), refused, services()),
                Err(flui_runtime::ui_runtime::UiRuntimeError::PixelRatio { bits }) if bits == refused.to_bits()
            ),
            "{refused}"
        );
    }
    // Each bound of the range builds one.
    for bound in [DevicePixelRatio::MIN.get(), DevicePixelRatio::MAX.get()] {
        assert!(
            UiRuntime::try_new(crate::owner_publication::window(), bound, services()).is_ok(),
            "{bound}"
        );
    }
    // A ratio in range reaches the renderer and the inherited scale alike.
    {
        let accepted = 2.0;
        let mut runtime =
            UiRuntime::try_new(crate::owner_publication::window(), accepted, services())
                .expect("runtime");
        let observed = Rc::new(Cell::new(0.0));
        runtime
            .attach_root_widget(&Reader(Rc::clone(&observed)))
            .expect("root");
        let mut sink = Sink {
            size: Rc::new(Cell::new((1600, 1200))),
            submitted: 0,
            paragraphs: Vec::new(),
        };
        assert!(
            runtime
                .pump(
                    &mut flui_runtime::pump::SampledClock(web_time::Instant::now()),
                    &mut sink
                )
                .presented()
        );
        assert_eq!(
            runtime.presentation_device_pixel_ratio_for_test(runtime.presentation_id()),
            Some(accepted)
        );
        assert_eq!(
            observed.get(),
            accepted,
            "initial renderer and inherited scale must agree"
        );
    }
}

fn resize_and_surface_restore_reach_the_product_frame() {
    let owner = OwnerHost::new();
    let runtime = crate::owner_publication::runtime();
    let observed = Rc::new(RefCell::new(Vec::new()));
    let text_scale = Rc::new(RefCell::new(Vec::new()));
    let contrast = Rc::default();
    runtime
        .attach_root_widget(&MetricsReader {
            observed: Rc::clone(&observed),
            contrast: Rc::clone(&contrast),
            text_scale: Rc::clone(&text_scale),
            owner: owner.clone(),
            brightness: Rc::default(),
            padding: Rc::default(),
        })
        .expect("mount actual widget");
    let address = owner
        .publication(owner.prepare_runtime(runtime))
        .expect("publish")
        .commit();
    let size = Rc::new(Cell::new((800, 600)));
    let effects = Effects {
        address,
        sink: RefCell::new(Sink {
            size: Rc::clone(&size),
            submitted: 0,
            paragraphs: Vec::new(),
        }),
        size,
        frame_time: Cell::new(web_time::Instant::now()),
        trace: RefCell::new(Vec::new()),
        expects_present: Cell::new(Some(true)),
        owner: owner.clone(),
        burst: Cell::new(false),
        native_sizes: RefCell::new(Vec::new()),
        fail_resize: Cell::new(false),
        fail_tail: Cell::new(false),
        geometry_gate: RefCell::new(None),
        accepted_at_turn_end: RefCell::default(),
    };
    let frames = owner.frame_dispatcher(address).expect("frame authority");
    frames
        .deliver(crate::VSYNC, &effects)
        .expect("initial frame");
    assert_eq!(
        observed.borrow().last(),
        Some(&(Size::new(800.0, 600.0), 1.0))
    );
    owner
        .presentation_dispatcher(address)
        .expect("window authority")
        .observe(
            WindowObservation::Metrics(crate::window_metrics(200.0, 100.0, 2.0)),
            &effects,
        )
        .expect("resize");
    frames
        .deliver(crate::VSYNC, &effects)
        .expect("resized frame");
    assert_eq!(
        observed.borrow().last(),
        Some(&(Size::new(200.0, 100.0), 2.0))
    );
    assert_eq!(effects.sink.borrow().submitted, 2);
    assert_eq!(*effects.trace.borrow(), ["frame", "native resize", "frame"]);
    assert_eq!(
        *effects.native_sizes.borrow(),
        [(Size::new(200.0, 100.0), 2.0)]
    );
    effects.expects_present.set(Some(false));
    frames
        .deliver(crate::VSYNC, &effects)
        .expect("settled idle frame");
    assert_eq!(effects.sink.borrow().submitted, 2);
    frames
        .surface_restored(&effects)
        .expect("surface restoration");
    effects.expects_present.set(Some(true));
    frames
        .deliver(crate::VSYNC, &effects)
        .expect("restored surface frame");
    assert_eq!(effects.sink.borrow().submitted, 3);
    // A scale the host reports reaches the renderer and the inherited
    // consumer alike, without a caller obtaining and mutating the root's
    // source.
    effects.size.set((200, 100));
    effects.expects_present.set(None);
    owner
        .presentation_dispatcher(address)
        .expect("window authority")
        .observe(
            WindowObservation::Metrics(crate::window_metrics(200.0, 100.0, 1.0)),
            &effects,
        )
        .expect("rescale");
    frames
        .deliver(crate::VSYNC, &effects)
        .expect("rescaled frame");
    assert_eq!(
        observed.borrow().last(),
        Some(&(Size::new(200.0, 100.0), 1.0)),
        "the host's scale updates the real inherited consumer",
    );
    assert!(
        owner.next_wake().is_ok(),
        "deadline snapshot resumes after the frame"
    );
    assert_eq!(
        text_scale.borrow().last(),
        Some(&TextSizing::linear(1.0).expect("valid scale"))
    );
    assert_eq!(contrast.borrow().last(), Some(&false));
    for preference in [Some(true), Some(false), Some(true), None] {
        let values = flui_platform::SystemPreferences::default();
        owner
            .update_preferences(
                preference.map_or_else(
                    || values.clone(),
                    |value| values.clone().with_high_contrast(value),
                ),
                &effects,
            )
            .expect("accept contrast observation");
        frames
            .deliver(crate::VSYNC, &effects)
            .expect("contrast frame");
        assert_eq!(
            contrast.borrow().last(),
            Some(&preference.unwrap_or(false)),
            "retained runtime subtree receives contrast, including unknown fallback"
        );
    }
    for scale in [2.0, 1.0] {
        owner
            .update_preferences(
                flui_platform::SystemPreferences::default()
                    .with_text_scale(scale)
                    .expect("valid observation"),
                &effects,
            )
            .expect("accept preference snapshot");
        frames
            .deliver(crate::VSYNC, &effects)
            .expect("preference frame");
        assert_eq!(
            text_scale.borrow().last(),
            Some(&TextSizing::linear(scale).expect("valid scale")),
            "preserved subtree observes the host preference"
        );
    }
    owner
        .update_preferences(
            flui_platform::SystemPreferences::default()
                .with_high_contrast(true)
                .with_text_scale(2.0)
                .expect("valid observation"),
            &effects,
        )
        .expect("late runtime seed");
    let fonts = flui_painting::FontCollection::new();
    let mut late = UiRuntime::try_new(
        crate::owner_publication::window(),
        1.0,
        flui_runtime::ui_runtime::RuntimeHostServices::new(
            std::sync::Arc::new(|| {}),
            std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            &fonts,
            flui_scheduler::ClockSource::Platform,
        )
        .with_preferences(
            owner
                .preferences()
                .expect("live host")
                .expect("accepted observations"),
        ),
    )
    .expect("late runtime");
    let initial = Rc::new(RefCell::new(Vec::new()));
    let initial_contrast = Rc::default();
    late.attach_root_widget(&flui_widgets::Column::new(vec![
        PreferenceReader(Rc::clone(&initial)).boxed(),
        ContrastReader(Rc::clone(&initial_contrast)).boxed(),
    ]))
    .expect("attach seeded root");
    let mut sink = Sink {
        size: Rc::new(Cell::new((800, 600))),
        submitted: 0,
        paragraphs: Vec::new(),
    };
    assert!(
        late.pump(
            &mut flui_runtime::pump::SampledClock(web_time::Instant::now()),
            &mut sink,
        )
        .presented()
    );
    assert_eq!(
        *initial.borrow(),
        [TextSizing::linear(2.0).expect("valid scale")],
        "first build observes accepted preferences"
    );
    assert_eq!(
        *initial_contrast.borrow(),
        [true],
        "first build receives contrast seed"
    );
    let other = OwnerHost::new();
    let refused = other
        .publication(other.prepare_runtime(late))
        .expect_err("a seed cannot cross host ownership");
    assert_eq!(
        refused.error,
        flui_runtime::owner::PublicationError::ForeignOwner
    );
    owner.shutdown(&effects);
    assert_eq!(owner.phase(), Ok(None));
}

fn a_secondary_window_observation_does_not_present_the_primary() {
    let owner = OwnerHost::new();
    let runtime = crate::owner_publication::runtime();
    runtime
        .attach_root_widget(&flui_widgets::SizedBox::new(80.0, 60.0))
        .expect("mount primary content");
    let primary = owner
        .publication(owner.prepare_runtime(runtime))
        .expect("publish primary")
        .commit();
    let secondary = owner
        .publication(
            owner
                .prepare_presentation(primary, crate::owner_publication::window())
                .expect("prepare contentless secondary"),
        )
        .expect("publish secondary")
        .commit();
    let size = Rc::new(Cell::new((800, 600)));
    let effects = Effects {
        address: primary,
        sink: RefCell::new(Sink {
            size: Rc::clone(&size),
            submitted: 0,
            paragraphs: Vec::new(),
        }),
        size,
        frame_time: Cell::new(web_time::Instant::now()),
        trace: RefCell::new(Vec::new()),
        expects_present: Cell::new(Some(true)),
        owner: owner.clone(),
        burst: Cell::new(false),
        native_sizes: RefCell::new(Vec::new()),
        fail_resize: Cell::new(false),
        fail_tail: Cell::new(false),
        geometry_gate: RefCell::new(None),
        accepted_at_turn_end: RefCell::default(),
    };
    let frames = owner.frame_dispatcher(primary).expect("primary frames");
    frames
        .deliver(crate::VSYNC, &effects)
        .expect("initial frame");
    effects.expects_present.set(Some(false));
    frames
        .deliver(crate::VSYNC, &effects)
        .expect("settled primary stays idle");
    owner
        .presentation_dispatcher(secondary)
        .expect("secondary authority")
        .observe(
            WindowObservation::Brightness(flui_platform::Brightness::Dark),
            &effects,
        )
        .expect("secondary appearance update");
    frames
        .deliver(crate::VSYNC, &effects)
        .expect("secondary observation leaves primary idle");
    assert_eq!(effects.sink.borrow().submitted, 1);
    owner.shutdown(&effects);
}

#[test]
fn owner_metrics_contract() {
    crate::table_test::run_table(
        "owner_metrics_contract",
        &[
            (
                "initial_inherited_scale_matches_the_renderer",
                initial_inherited_scale_matches_the_renderer as fn(),
            ),
            (
                "bold_text_changes_the_painted_glyphs",
                bold_text_changes_the_painted_glyphs as fn(),
            ),
            (
                "preferred_locales_select_resources_and_direction",
                preferred_locales_select_resources_and_direction as fn(),
            ),
            (
                "regional_formats_reach_media_query",
                regional_formats_reach_media_query as fn(),
            ),
            (
                "native_geometry_controls_admission_and_retries_without_a_frame",
                native_geometry_controls_admission_and_retries_without_a_frame as fn(),
            ),
            (
                "late_geometry_recovery_is_isolated_per_presentation",
                late_geometry_recovery_is_isolated_per_presentation as fn(),
            ),
            (
                "native_fling_profile_controls_real_scroll_inertia",
                native_fling_profile_controls_real_scroll_inertia as fn(),
            ),
            (
                "wheel_preferences_reach_the_next_mounted_input",
                wheel_preferences_reach_the_next_mounted_input as fn(),
            ),
            (
                "gesture_preferences_are_captured_in_input_order_before_a_frame",
                gesture_preferences_are_captured_in_input_order_before_a_frame as fn(),
            ),
            (
                "gesture_values_follow_the_presentation_display",
                gesture_values_follow_the_presentation_display as fn(),
            ),
            (
                "a_failed_move_keeps_its_regions_subscribers_and_row",
                a_failed_move_keeps_its_regions_subscribers_and_row as fn(),
            ),
            (
                "accessibility_floor_holds_under_an_authored_scope",
                accessibility_floor_holds_under_an_authored_scope as fn(),
            ),
            (
                "preference_fanout_survives_a_failing_runtime",
                preference_fanout_survives_a_failing_runtime as fn(),
            ),
            (
                "preference_fanout_passes_a_closed_sibling",
                preference_fanout_passes_a_closed_sibling as fn(),
            ),
            (
                "a_revision_is_accepted_before_the_turn_that_delivers_it",
                a_revision_is_accepted_before_the_turn_that_delivers_it as fn(),
            ),
            (
                "an_older_preference_revision_cannot_replace_a_newer_seed",
                an_older_preference_revision_cannot_replace_a_newer_seed as fn(),
            ),
            (
                "queued_preferences_are_not_coalesced_across_an_input",
                queued_preferences_are_not_coalesced_across_an_input as fn(),
            ),
            (
                "text_scale_reaches_a_late_runtime_and_its_later_presentation",
                text_scale_reaches_a_late_runtime_and_its_later_presentation as fn(),
            ),
            (
                "a_secondary_window_observation_does_not_present_the_primary",
                a_secondary_window_observation_does_not_present_the_primary as fn(),
            ),
            (
                "resize_failure_preserves_other_batched_window_state",
                resize_failure_preserves_other_batched_window_state as fn(),
            ),
            (
                "pointer_stream_and_keyboard_survive_interleaved_resize",
                pointer_stream_and_keyboard_survive_interleaved_resize as fn(),
            ),
            (
                "queued_state_bursts_coalesce_between_observing_frames",
                queued_state_bursts_coalesce_between_observing_frames as fn(),
            ),
            (
                "resize_and_surface_restore_reach_the_product_frame",
                resize_and_surface_restore_reach_the_product_frame as fn(),
            ),
        ],
    );
}

fn bold_text_changes_the_painted_glyphs() {
    use flui_foundation::TextDirection;
    use flui_painting::typography::{FontVariation, FontWeight, OpenTypeTag, TextSpan, TextStyle};
    use flui_platform::{SystemPreferences, TextWeightPreference};
    use flui_runtime::ui_runtime::RuntimeHostServices;
    use std::sync::{Arc, atomic::AtomicBool};

    let fonts = flui_painting::FontCollection::new();
    fonts
        .register_font(include_bytes!(
            "../../../flui-painting/assets/fonts/probe-variable-wght.ttf"
        ))
        .expect("the generated variable face loads");
    for (kind, override_weight) in [
        ("Text", None),
        ("Text::rich", None),
        ("EditableText", None),
        ("Text", Some(0)),
        ("Text::rich", Some(0)),
        ("EditableText", Some(0)),
        ("Text", Some(100)),
        ("Text::rich", Some(100)),
        ("EditableText", Some(100)),
    ] {
        let runtime = UiRuntime::try_new(
            crate::owner_publication::window(),
            1.0,
            RuntimeHostServices::new(
                Arc::new(|| {}),
                Arc::new(AtomicBool::new(false)),
                &fonts,
                flui_scheduler::ClockSource::Platform,
            ),
        )
        .expect("text runtime");
        let style = TextStyle::default()
            .with_font_family("FLUI Probe Variable")
            .with_font_weight(FontWeight::W400)
            .with_font_size(24.0);
        let text_root = |text: &str| match kind {
            "Text" => flui_widgets::Text::new(text).style(style.clone()).boxed(),
            "Text::rich" => flui_widgets::Text::rich(TextSpan::styled(text, style.clone())).boxed(),
            "EditableText" => flui_widgets::EditableText::new(
                flui_widgets::TextEditingController::with_text(text),
                flui_interaction::focus::FocusNode::new(),
            )
            .text_style(style.clone())
            .boxed(),
            _ => unreachable!(),
        };
        let root = text_root("AA");
        let root = if let Some(adjustment) = override_weight {
            flui_view::environment::MediaQuery::new(
                flui_view::environment::MediaQueryData {
                    font_weight_adjustment: adjustment,
                    ..flui_view::environment::MediaQueryData::default()
                },
                root,
            )
            .boxed()
        } else {
            root
        };
        runtime
            .attach_root_widget(&root)
            .expect("mount real text consumer");
        let owner = OwnerHost::new();
        let address = owner
            .publication(owner.prepare_runtime(runtime))
            .expect("publish text runtime")
            .commit();
        let size = Rc::new(Cell::new((800, 600)));
        let effects = Effects {
            address,
            sink: RefCell::new(Sink {
                size: Rc::clone(&size),
                submitted: 0,
                paragraphs: Vec::new(),
            }),
            size,
            frame_time: Cell::new(web_time::Instant::now()),
            trace: RefCell::new(Vec::new()),
            expects_present: Cell::new(None),
            owner: owner.clone(),
            burst: Cell::new(false),
            native_sizes: RefCell::new(Vec::new()),
            fail_resize: Cell::new(false),
            fail_tail: Cell::new(false),
            geometry_gate: RefCell::new(None),
            accepted_at_turn_end: RefCell::default(),
        };
        let frames = owner
            .frame_dispatcher(address)
            .expect("text frame authority");
        let coordinates = || {
            let sink = effects.sink.borrow();
            assert_eq!(
                sink.paragraphs.len(),
                1,
                "one paragraph reaches the submitted frame"
            );
            let paragraph = &sink.paragraphs[0];
            assert_eq!(paragraph.text(), "AA");
            let runs: Vec<_> = paragraph.runs().collect();
            assert_eq!(runs.len(), 1, "the generated family shapes one run");
            assert_eq!(
                runs[0].face().blob().bytes().as_ref().as_ref(),
                include_bytes!("../../../flui-painting/assets/fonts/probe-variable-wght.ttf"),
                "the submitted frame carries the registered variable face"
            );
            match runs[0].coords() {
                [] => vec![0], // A default variable instance may omit its zero coordinates.
                [weight] => vec![*weight],
                coords => panic!("the generated face has one weight axis, got {coords:?}"),
            }
        };
        frames
            .deliver(crate::VSYNC, &effects)
            .expect("initial text frame");
        let authored = coordinates();
        for (preference, expected) in [
            (Some(TextWeightPreference::NoPreference), 400.0),
            (Some(TextWeightPreference::Bold), 700.0),
            (Some(TextWeightPreference::from_adjustment(237)), 637.0),
            (Some(TextWeightPreference::from_adjustment(-137)), 263.0),
            (
                Some(TextWeightPreference::from_adjustment(i32::MAX)),
                1000.0,
            ),
            (Some(TextWeightPreference::from_adjustment(i32::MIN)), 1.0),
            (Some(TextWeightPreference::NoPreference), 400.0),
            (None, 400.0),
        ] {
            let values = preference.map_or_else(SystemPreferences::default, |value| {
                SystemPreferences::default().with_text_weight(value)
            });
            owner
                .update_preferences(values, &effects)
                .expect("accept text-weight observation");
            frames
                .deliver(crate::VSYNC, &effects)
                .expect("text-weight frame");
            let resolved = coordinates();
            if preference == Some(TextWeightPreference::Bold) && override_weight.is_none() {
                assert!(
                    resolved[0] > authored[0],
                    "accepted Bold Text must select a heavier painted font instance: authored={authored:?}, resolved={resolved:?}"
                );
            }
            if (preference.is_none() || preference == Some(TextWeightPreference::NoPreference))
                && override_weight.is_none()
            {
                assert_eq!(
                    resolved, authored,
                    "off or unknown restores authored weight"
                );
            }
            let expected = match override_weight {
                Some(0) => 400.0,
                Some(_) => 500.0,
                None => expected,
            };
            let mut reference = flui_painting::TextPainter::new()
                .with_text(TextSpan::styled(
                    "AA",
                    style
                        .clone()
                        .with_font_variations([FontVariation::new(OpenTypeTag::WEIGHT, expected)]),
                ))
                .with_text_direction(TextDirection::Ltr);
            reference
                .layout(&mut flui_painting::TextContext::new(&fonts), 0.0, 800.0)
                .expect("the authored weight reference has valid text layout inputs");
            let mut canvas = flui_painting::Canvas::new();
            reference.paint(&mut canvas, flui_foundation::geometry::Offset::ZERO);
            let mut expected_coords = canvas
                .finish()
                .iter()
                .find_map(|command| {
                    if let flui_painting::DrawOp::Paragraph { paragraph, .. } = &command.op {
                        Some(
                            paragraph
                                .runs()
                                .next()
                                .expect("reference run")
                                .coords()
                                .to_vec(),
                        )
                    } else {
                        None
                    }
                })
                .expect("reference paragraph");
            if expected_coords.is_empty() {
                expected_coords.push(0);
            }
            assert_eq!(
                resolved, expected_coords,
                "{kind} must paint the exact projected weight"
            );
        }
        if override_weight.is_none() {
            owner
                .update_preferences(
                    SystemPreferences::default().with_text_weight(TextWeightPreference::Bold),
                    &effects,
                )
                .expect("seed a late text runtime");
            let mut late = UiRuntime::try_new(
                crate::owner_publication::window(),
                1.0,
                RuntimeHostServices::new(
                    Arc::new(|| {}),
                    Arc::new(AtomicBool::new(false)),
                    &fonts,
                    flui_scheduler::ClockSource::Platform,
                )
                .with_preferences(
                    owner
                        .preferences()
                        .expect("live text owner")
                        .expect("accepted text-weight observation"),
                ),
            )
            .expect("late text runtime");
            let late_root = text_root("AA");
            late.attach_root_widget(&late_root)
                .expect("mount late text consumer");
            let mut sink = Sink {
                size: Rc::new(Cell::new((800, 600))),
                submitted: 0,
                paragraphs: Vec::new(),
            };
            assert!(
                late.pump(
                    &mut flui_runtime::pump::SampledClock(web_time::Instant::now()),
                    &mut sink,
                )
                .presented()
            );
            let late_paragraph = sink.paragraphs.first().expect("late painted paragraph");
            assert_eq!(late_paragraph.text(), "AA");
            let late_run = late_paragraph.runs().next().expect("late painted run");
            assert_eq!(
                late_run.face().blob().bytes().as_ref().as_ref(),
                include_bytes!("../../../flui-painting/assets/fonts/probe-variable-wght.ttf"),
            );
            assert!(
                late_run.coords().first().copied().unwrap_or(0) > authored[0],
                "{kind}'s first painted frame must use the accepted heavier instance"
            );
            let accepted_coords = late_run.coords().to_vec();
            let primary = late.presentation_id();
            let secondary = late.install_presentation(
                late.assemble_presentation(crate::owner_publication::window())
                    .expect("the presentation is assembled"),
            );
            late.attach_root_widget_to(secondary, &text_root("AAA"))
                .expect("mount a late presentation's real text consumer");
            assert!(
                late.pump(
                    &mut flui_runtime::pump::SampledClock(web_time::Instant::now()),
                    &mut sink,
                )
                .presented()
            );
            let paragraph = sink.paragraphs.first().expect("late presentation frame");
            assert_eq!(
                paragraph.text(),
                "AAA",
                "the new presentation produced this frame"
            );
            let run = paragraph.runs().next().expect("late presentation run");
            assert_eq!(
                run.face().blob().bytes().as_ref().as_ref(),
                include_bytes!("../../../flui-painting/assets/fonts/probe-variable-wght.ttf"),
            );
            assert_eq!(
                run.coords(),
                accepted_coords,
                "{kind}'s first late-presentation frame must retain the accepted weight"
            );
            // Only one presentation needs content after this seed proof;
            // simultaneous presentation submit routing is a separate contract.
            assert!(late.close_presentation_entered(primary));
            let late_address = owner
                .publication(owner.prepare_runtime(late))
                .expect("publish late text runtime")
                .commit();
            let late_effects = Effects {
                address: late_address,
                size: Rc::clone(&sink.size),
                sink: RefCell::new(sink),
                frame_time: Cell::new(web_time::Instant::now()),
                trace: RefCell::new(Vec::new()),
                expects_present: Cell::new(None),
                owner: owner.clone(),
                burst: Cell::new(false),
                native_sizes: RefCell::new(Vec::new()),
                fail_resize: Cell::new(false),
                fail_tail: Cell::new(false),
                geometry_gate: RefCell::new(None),
                accepted_at_turn_end: RefCell::default(),
            };
            owner
                .update_preferences(
                    SystemPreferences::default()
                        .with_text_weight(TextWeightPreference::NoPreference),
                    &effects,
                )
                .expect("restore both text runtimes");
            owner
                .frame_dispatcher(late_address)
                .expect("late frame authority")
                .deliver(crate::VSYNC, &late_effects)
                .expect("late text-weight frame");
            let sink = late_effects.sink.borrow();
            let restored = sink.paragraphs[0].runs().next().expect("restored run");
            let restored = match restored.coords() {
                [] => vec![0],
                coords => coords.to_vec(),
            };
            assert_eq!(
                restored, authored,
                "{kind} restores its authored late-runtime weight"
            );
        }
        owner.shutdown(&effects);
    }
}

/// The user's regional formats reach `MediaQuery::regional_formats_of` with
/// the accepted snapshot (ADR-0278), and a reader of them rebuilds only when
/// they change. Fails if the runtime's commit drops the formats, or the
/// field is not its own dependency.
fn regional_formats_reach_media_query() {
    use flui_platform::{HourCycle, RegionalFormats, SystemPreferences, Weekday};

    #[derive(Clone, StatelessView)]
    struct RegionalReader(Rc<RefCell<Vec<RegionalFormats>>>);

    impl StatelessView for RegionalReader {
        fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
            let formats = flui_view::environment::MediaQuery::regional_formats_of(ctx)
                .expect("runtime root preference");
            self.0.borrow_mut().push(formats);
            flui_widgets::Text::new("Formats")
        }
    }

    let owner = OwnerHost::new();
    let runtime = crate::owner_publication::runtime();
    let observed = Rc::new(RefCell::new(Vec::new()));
    runtime
        .attach_root_widget(&RegionalReader(Rc::clone(&observed)))
        .expect("mount regional reader");
    let address = owner
        .publication(owner.prepare_runtime(runtime))
        .expect("publish regional reader")
        .commit();
    let effects = Effects::new(address, &owner);
    let frames = owner.frame_dispatcher(address).expect("reader frames");
    frames
        .deliver(crate::VSYNC, &effects)
        .expect("initial frame");
    assert_eq!(*observed.borrow(), [RegionalFormats::default()]);

    let formats = RegionalFormats::default()
        .with_first_weekday(Weekday::Monday)
        .with_hour_cycle(HourCycle::H23);
    let with_formats = SystemPreferences::default().with_regional(formats.clone());
    owner
        .update_preferences(with_formats.clone(), &effects)
        .expect("publish regional formats");
    frames
        .deliver(crate::VSYNC, &effects)
        .expect("formats frame");
    assert_eq!(
        observed.borrow().last(),
        Some(&formats),
        "the accepted formats reach the reader"
    );

    let builds = observed.borrow().len();
    owner
        .update_preferences(with_formats.with_high_contrast(true), &effects)
        .expect("publish contrast");
    frames
        .deliver(crate::VSYNC, &effects)
        .expect("contrast frame");
    assert_eq!(
        observed.borrow().len(),
        builds,
        "another preference does not rebuild a reader of the formats"
    );
    owner.shutdown(&effects);
}

fn preferred_locales_select_resources_and_direction() {
    use flui_foundation::TextDirection;
    use flui_platform::{Locale, SystemPreferences};
    use flui_widgets::{
        BoxedLocalizationsDelegate, Directionality, GlobalWidgetsLocalizationsDelegate,
        Localizations, LocalizationsDelegate,
    };

    #[derive(Debug)]
    struct Greeting(&'static str);

    #[derive(Debug)]
    struct Greetings;

    impl LocalizationsDelegate for Greetings {
        type Resources = Greeting;

        fn is_supported(&self, locale: &Locale) -> bool {
            *locale == Locale::en_us()
                || *locale == Locale::try_new("ar", None::<&str>).expect("valid Arabic locale")
                || ["ca-ES", "ca-ES-valencia"].iter().any(|tag| {
                    *locale
                        == tag
                            .parse::<Locale>()
                            .expect("valid Catalan resource locale")
                })
        }

        fn load(&self, locale: &Locale) -> Greeting {
            Greeting(match locale.to_language_tag().as_str() {
                "ar" => "مرحبا",
                "ca-ES" => "Sortir",
                "ca-ES-valencia" => "Eixir",
                _ => "Hello",
            })
        }
    }

    #[derive(Clone, StatelessView)]
    struct LocalizedContent(Rc<RefCell<Vec<(&'static str, TextDirection)>>>);

    impl StatelessView for LocalizedContent {
        fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
            let greeting = Localizations::of::<Greeting>(ctx);
            self.0
                .borrow_mut()
                .push((greeting.0, Directionality::of(ctx)));
            flui_widgets::Text::new(greeting.0)
        }
    }

    for (explicit, overridden) in [
        (None, None),
        (Some(Locale::en_us()), Some(("Hello", TextDirection::Ltr))),
        (
            Some(Locale::try_new("ar", None::<&str>).expect("valid Arabic locale")),
            Some(("مرحبا", TextDirection::Rtl)),
        ),
    ] {
        let owner = OwnerHost::new();
        let runtime = crate::owner_publication::runtime();
        let observed = Rc::new(RefCell::new(Vec::new()));
        let supported = vec![
            Locale::en_us(),
            Locale::try_new("ar", None::<&str>).expect("valid Arabic locale"),
            "ca-ES".parse().expect("valid Catalan resource locale"),
            "ca-ES-valencia"
                .parse()
                .expect("valid Valencian resource locale"),
        ];
        let app = flui_widgets::WidgetsApp::new(LocalizedContent(Rc::clone(&observed)))
            .localizations_delegates(vec![
                BoxedLocalizationsDelegate::new(Greetings),
                BoxedLocalizationsDelegate::new(GlobalWidgetsLocalizationsDelegate),
            ]);
        let app = if let Some(locale) = explicit {
            app.supported_locales(supported).locale(locale)
        } else {
            // The application names none, so it supports what its package
            // declares.
            runtime.set_application_locales(Some(supported.into()));
            app
        };
        runtime
            .attach_root_widget(&app)
            .expect("mount localized app");
        let address = owner
            .publication(owner.prepare_runtime(runtime))
            .expect("publish localized runtime")
            .commit();
        let size = Rc::new(Cell::new((800, 600)));
        let effects = Effects {
            address,
            sink: RefCell::new(Sink {
                size: Rc::clone(&size),
                submitted: 0,
                paragraphs: Vec::new(),
            }),
            size,
            frame_time: Cell::new(web_time::Instant::now()),
            trace: RefCell::new(Vec::new()),
            expects_present: Cell::new(None),
            owner: owner.clone(),
            burst: Cell::new(false),
            native_sizes: RefCell::new(Vec::new()),
            fail_resize: Cell::new(false),
            fail_tail: Cell::new(false),
            geometry_gate: RefCell::new(None),
            accepted_at_turn_end: RefCell::default(),
        };
        let frames = owner.frame_dispatcher(address).expect("localized frames");
        frames
            .deliver(crate::VSYNC, &effects)
            .expect("fallback frame");
        assert_eq!(
            observed.borrow().last(),
            Some(&overridden.unwrap_or(("Hello", TextDirection::Ltr)))
        );
        for (locales, expected) in [
            (
                Some(vec![
                    Locale::try_new("ar", None::<&str>).expect("valid Arabic locale"),
                    Locale::en_us(),
                ]),
                ("مرحبا", TextDirection::Rtl),
            ),
            (
                Some(vec![
                    Locale::en_us(),
                    Locale::try_new("ar", None::<&str>).expect("valid Arabic locale"),
                ]),
                ("Hello", TextDirection::Ltr),
            ),
            (Some(vec![]), ("Hello", TextDirection::Ltr)),
            (
                Some(vec![
                    Locale::try_new("fr", None::<&str>).expect("valid French locale"),
                ]),
                ("Hello", TextDirection::Ltr),
            ),
            (
                Some(vec![
                    Locale::try_new("ar", None::<&str>).expect("valid Arabic locale"),
                ]),
                ("مرحبا", TextDirection::Rtl),
            ),
            (
                Some(vec![
                    "en-US-u-hc-h12".parse().expect("valid extended preference"),
                ]),
                ("Hello", TextDirection::Ltr),
            ),
            (None, ("Hello", TextDirection::Ltr)),
            (
                Some(vec![
                    "ca-ES-valencia".parse().expect("valid preferred variant"),
                ]),
                ("Eixir", TextDirection::Ltr),
            ),
            (
                Some(vec!["ca-ES".parse().expect("valid preferred language")]),
                ("Sortir", TextDirection::Ltr),
            ),
        ] {
            let values = match locales {
                Some(locales) => SystemPreferences::default().with_locales(locales),
                None => SystemPreferences::default(),
            };
            owner
                .update_preferences(values, &effects)
                .expect("publish ordered languages");
            frames
                .deliver(crate::VSYNC, &effects)
                .expect("localized frame");
            assert_eq!(
                observed.borrow().last(),
                Some(&overridden.unwrap_or(expected)),
                "host language order must reach real app resources and direction"
            );
        }
        if overridden.is_none() {
            owner
                .update_preferences(
                    SystemPreferences::default().with_locales(vec![
                        Locale::try_new("ar", None::<&str>).expect("valid Arabic locale"),
                    ]),
                    &effects,
                )
                .expect("language before late runtime exists");
            let mut late = UiRuntime::try_new(
                crate::owner_publication::window(),
                1.0,
                flui_runtime::ui_runtime::RuntimeHostServices::new(
                    std::sync::Arc::new(|| {}),
                    std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
                    &flui_painting::FontCollection::new(),
                    flui_scheduler::ClockSource::Platform,
                )
                .with_preferences(
                    owner
                        .preferences()
                        .expect("live owner")
                        .expect("accepted languages"),
                ),
            )
            .expect("late localized runtime");
            let initial = Rc::new(RefCell::new(Vec::new()));
            late.attach_root_widget(
                &flui_widgets::WidgetsApp::new(LocalizedContent(Rc::clone(&initial)))
                    .supported_locales(vec![
                        Locale::en_us(),
                        Locale::try_new("ar", None::<&str>).expect("valid Arabic locale"),
                    ])
                    .localizations_delegates(vec![
                        BoxedLocalizationsDelegate::new(Greetings),
                        BoxedLocalizationsDelegate::new(GlobalWidgetsLocalizationsDelegate),
                    ]),
            )
            .expect("late root");
            let mut sink = Sink {
                size: Rc::new(Cell::new((800, 600))),
                submitted: 0,
                paragraphs: Vec::new(),
            };
            assert!(
                late.pump(
                    &mut flui_runtime::pump::SampledClock(web_time::Instant::now()),
                    &mut sink
                )
                .presented()
            );
            assert_eq!(
                *initial.borrow(),
                [("مرحبا", TextDirection::Rtl)],
                "first build must load the latest host language, without an English intermediate build"
            );
            let late_address = owner
                .publication(owner.prepare_runtime(late))
                .expect("publish late localized runtime")
                .commit();
            let late_effects = Effects {
                address: late_address,
                size: Rc::clone(&sink.size),
                sink: RefCell::new(sink),
                frame_time: Cell::new(web_time::Instant::now()),
                trace: RefCell::default(),
                expects_present: Cell::new(Some(true)),
                owner: owner.clone(),
                burst: Cell::new(false),
                native_sizes: RefCell::default(),
                fail_resize: Cell::new(false),
                fail_tail: Cell::new(false),
                geometry_gate: RefCell::new(None),
                accepted_at_turn_end: RefCell::default(),
            };
            owner
                .update_preferences(
                    SystemPreferences::default().with_locales(vec![Locale::en_us()]),
                    &effects,
                )
                .expect("update both localized runtimes");
            for (recipient, resources) in [(&effects, &observed), (&late_effects, &initial)] {
                owner
                    .frame_dispatcher(recipient.address)
                    .expect("live localized recipient")
                    .deliver(crate::VSYNC, recipient)
                    .expect("localized recipient frame");
                assert_eq!(
                    resources.borrow().last(),
                    Some(&("Hello", TextDirection::Ltr))
                );
            }
        }
        owner.shutdown(&effects);
    }
}

fn native_fling_profile_controls_real_scroll_inertia() {
    use flui_foundation::{
        ManualClock, MonotonicClock,
        geometry::{DevicePixelRatio, Point},
    };
    use flui_platform::input::pointer::{
        PointerButton, PointerButtons, PointerEvent, PointerKind, PointerMove, PointerPosition,
        PointerPress, PointerRelease, PointerSample, PointerSource,
    };
    use flui_platform::{FlingSpeeds, GestureGeometry, PlatformInput, SystemPreferences};
    use std::{
        sync::{Arc, atomic::AtomicBool},
        time::Duration,
    };
    let profile = |min, max| {
        Some(
            GestureGeometry::new(DevicePixelRatio::ONE)
                .with_fling_speeds(FlingSpeeds::try_new(min, max).expect("fling range")),
        )
    };
    let event = |millis: u64, y: f64, phase: u8| {
        let info = PointerSource::new(
            flui_interaction::ids::PointerId::try_from(1).expect("pointer"),
            PointerKind::Touch,
        );
        let buttons = PointerButtons::NONE.with(PointerButton::PRIMARY);
        let sample = PointerSample::new(
            flui_platform::EventTime::from_nanos(millis * 1_000_000),
            PointerPosition::try_new(Point::new(150.0, y)).expect("position"),
        );
        match phase {
            0 => PointerEvent::Down(PointerPress::new(
                info,
                PointerButton::PRIMARY,
                buttons,
                sample,
            )),
            1 => PointerEvent::Move(PointerMove::new(info, buttons, sample)),
            _ => PointerEvent::Up(PointerRelease::new(
                info,
                PointerButton::PRIMARY,
                PointerButtons::NONE,
                sample,
            )),
        }
    };
    let owner = OwnerHost::new();
    let clock = ManualClock::new();
    let window = ScriptedGeometry::new(Ok(profile(50.0, 300.0)), None);
    let runtime = UiRuntime::try_new(
        flui_runtime::presentation::PresentationWindow::new(window.platform(), None),
        1.0,
        flui_runtime::ui_runtime::RuntimeHostServices::new(
            Arc::new(|| {}),
            Arc::new(AtomicBool::new(false)),
            &flui_painting::FontCollection::new(),
            flui_scheduler::ClockSource::Manual(clock.clone()),
        ),
    )
    .expect("native geometry runtime");
    let controller = flui_widgets::ScrollController::new();
    controller
        .update_dimensions(300.0, 0.0, 4700.0)
        .expect("ordered extents");
    runtime
        .attach_root_widget(
            &flui_widgets::SingleChildScrollView::new()
                .controller(controller.clone())
                .child(flui_widgets::SizedBox::new(300.0, 5000.0)),
        )
        .expect("mount scrolling consumer");
    let address = owner
        .publication(owner.prepare_runtime(runtime))
        .expect("publish")
        .commit();
    let size = Rc::new(Cell::new((300, 300)));
    let effects = Effects {
        address,
        sink: RefCell::new(Sink {
            size: Rc::clone(&size),
            submitted: 0,
            paragraphs: Vec::new(),
        }),
        size,
        frame_time: Cell::new(clock.now()),
        trace: RefCell::default(),
        expects_present: Cell::new(None),
        owner: owner.clone(),
        burst: Cell::new(false),
        native_sizes: RefCell::default(),
        fail_resize: Cell::new(false),
        fail_tail: Cell::new(false),
        geometry_gate: RefCell::new(None),
        accepted_at_turn_end: RefCell::default(),
    };
    let frames = owner.frame_dispatcher(address).expect("frames");
    let target = owner.presentation_dispatcher(address).expect("input");
    let frame = || {
        clock.advance(Duration::from_millis(16));
        effects.frame_time.set(
            clock
                .now()
                .checked_sub(Duration::from_millis(16))
                .expect("advanced frame clock"),
        );
        frames
            .deliver(crate::VSYNC, &effects)
            .expect("actual runtime frame");
    };
    frame();
    controller.jump_to(500.0).expect("no build is running");
    for attempt in 0..3 {
        target
            .input(
                PlatformInput::Pointer(event(u64::from(attempt * 100), 250.0, 0)),
                &effects,
            )
            .expect("admit touch drag");
        for sample in 1_u32..=5 {
            clock.advance(Duration::from_millis(10));
            target
                .input(
                    PlatformInput::Pointer(event(
                        u64::from(attempt * 100 + sample * 10),
                        250.0 - f64::from(sample) * 20.0,
                        1,
                    )),
                    &effects,
                )
                .expect("measured touch movement");
        }
        if attempt == 0 {
            window.set_answer(Ok(profile(5000.0, 5000.0)));
            owner
                .update_preferences(
                    SystemPreferences::default().with_high_contrast(true),
                    &effects,
                )
                .expect("new profile before old contact ends");
        }
        target
            .input(
                PlatformInput::Pointer(event(u64::from(attempt * 100 + 50), 150.0, 2)),
                &effects,
            )
            .expect("terminal touch motion");
        let released = controller.pixels();
        frame();
        frame();
        let coast = controller.pixels() - released;
        if attempt == 1 {
            assert_eq!(coast, 0.0, "fresh native minimum refuses terminal inertia");
            window.set_answer(Ok(profile(50.0, 600.0)));
            owner
                .update_preferences(SystemPreferences::default(), &effects)
                .expect("third profile");
        } else {
            let bound = if attempt == 0 { 10.0 } else { 20.0 };
            assert!(
                coast > 0.0 && coast < bound,
                "native admission profile controls actual terminal coast: attempt {attempt}, coast {coast}"
            );
        }
    }
    owner.shutdown(&effects);
}

fn late_geometry_recovery_is_isolated_per_presentation() {
    use flui_foundation::{
        ManualClock, MonotonicClock,
        geometry::{DevicePixelRatio, Offset},
    };
    use flui_interaction::{
        events::PointerKind,
        testing::input::{pointer_down, pointer_move, pointer_up},
    };
    use flui_platform::{
        Distance, GestureGeometry, PlatformInput, PreferenceQueryError, SystemPreferences,
    };
    use std::{
        sync::{Arc, atomic::AtomicBool},
        time::Duration,
    };

    let owner = OwnerHost::new();
    let clock = ManualClock::new();
    let mut recipients = Vec::new();
    for ratio in [1.0, 2.0] {
        let window = Rc::new(ScriptedGeometry::new(
            Err(PreferenceQueryError::Unsupported(
                flui_platform::Unsupported::new(flui_platform::UnsupportedReason::Unavailable),
            )),
            None,
        ));
        let fonts = flui_painting::FontCollection::new();
        let mut services = flui_runtime::ui_runtime::RuntimeHostServices::new(
            Arc::new(|| {}),
            Arc::new(AtomicBool::new(false)),
            &fonts,
            flui_scheduler::ClockSource::Manual(clock.clone()),
        );
        if let Some(snapshot) = owner.preferences().expect("host preferences") {
            services = services.with_preferences(snapshot);
        }
        let runtime = UiRuntime::try_new(
            flui_runtime::presentation::PresentationWindow::new(window.platform(), None),
            ratio,
            services,
        )
        .expect("late runtime");
        let taps = Rc::new(Cell::new(0));
        let output = Rc::clone(&taps);
        runtime
            .attach_root_widget(
                &flui_widgets::GestureDetector::new()
                    .on_tap(move |_| output.set(output.get() + 1))
                    .child(flui_widgets::ColoredBox::new(
                        flui_painting::styling::Color::RED,
                    )),
            )
            .expect("mounted cold recipient");
        let address = owner
            .publication(owner.prepare_runtime(runtime))
            .expect("publish recipient")
            .commit();
        let size = Rc::new(Cell::new((800, 600)));
        let effects = Effects {
            address,
            sink: RefCell::new(Sink {
                size: Rc::clone(&size),
                submitted: 0,
                paragraphs: Vec::new(),
            }),
            size,
            frame_time: Cell::new(clock.now()),
            trace: RefCell::default(),
            expects_present: Cell::new(None),
            owner: owner.clone(),
            burst: Cell::new(false),
            native_sizes: RefCell::default(),
            fail_resize: Cell::new(false),
            fail_tail: Cell::new(false),
            geometry_gate: RefCell::new(None),
            accepted_at_turn_end: RefCell::default(),
        };
        owner
            .frame_dispatcher(address)
            .expect("frame")
            .deliver(crate::VSYNC, &effects)
            .expect("first cold layout");
        if recipients.is_empty() {
            owner
                .update_preferences(
                    SystemPreferences::default().with_high_contrast(true),
                    &effects,
                )
                .expect("accepted host snapshot before late recipient");
        }
        recipients.push((window, effects, taps, ratio));
    }
    let tap = |index: usize| {
        let (_, effects, _, _) = &recipients[index];
        let target = owner
            .presentation_dispatcher(effects.address)
            .expect("input");
        for event in [
            pointer_down(Offset::new(40.0, 40.0), PointerKind::Touch).expect("down"),
            pointer_move(Offset::new(45.0, 40.0), PointerKind::Touch).expect("move"),
            pointer_up(Offset::new(45.0, 40.0), PointerKind::Touch).expect("up"),
        ] {
            target
                .input(PlatformInput::Pointer(event), effects)
                .expect("contact");
        }
    };
    tap(0);
    tap(1);
    assert_eq!(
        (recipients[0].2.get(), recipients[1].2.get()),
        (1, 1),
        "both cold presentations admit baseline contacts"
    );
    let before = recipients
        .iter()
        .map(|(window, _, _, _)| window.calls.get())
        .collect::<Vec<_>>();
    for (window, _, _, ratio) in &recipients {
        window.set_answer(Ok(Some(
            GestureGeometry::new(DevicePixelRatio::try_new(*ratio).expect("ratio"))
                .with_touch_slop(Distance::try_new(2.0).expect("slop")),
        )));
    }
    clock.advance(Duration::from_millis(101));
    owner
        .runtime_dispatcher(recipients[1].1.address.ui_runtime_id)
        .expect("late runtime")
        .deliver(
            flui_runtime::owner::RuntimeOperation::Background,
            &recipients[1].1,
        )
        .expect("late recovery");
    assert_eq!(
        recipients[0].0.calls.get(),
        before[0],
        "another runtime's turn cannot consume the first presentation's debt"
    );
    assert_eq!(recipients[1].0.calls.get(), before[1] + 1);
    tap(0);
    tap(1);
    assert_eq!(
        (recipients[0].2.get(), recipients[1].2.get()),
        (2, 1),
        "only recovered presentation adopts its exact DPI profile"
    );
    owner
        .presentation_dispatcher(recipients[0].1.address)
        .expect("first presentation")
        .close(&recipients[0].1)
        .expect("close pending recipient");
    assert_eq!(
        owner.next_wake().expect("remaining presentation"),
        None,
        "closing one recipient cancels only its unresolved query"
    );
    clock.advance(Duration::from_secs(2));
    owner
        .runtime_dispatcher(recipients[1].1.address.ui_runtime_id)
        .expect("surviving runtime")
        .deliver(
            flui_runtime::owner::RuntimeOperation::Background,
            &recipients[1].1,
        )
        .expect("survivor continues");
    tap(1);
    assert_eq!(recipients[1].2.get(), 1);
    assert_eq!(
        recipients[0].0.calls.get(),
        before[0],
        "closed query cannot revive"
    );
    owner.shutdown(&recipients[1].1);
}

/// What a gesture-geometry query answers.
type GeometryAnswer =
    Result<Option<flui_platform::GestureGeometry>, flui_platform::PreferenceQueryError>;

/// A window over the shared one whose gesture-geometry query the test scripts, counts, slows
/// and fails.
struct ScriptedGeometry {
    window: Rc<flui_platform::testing::MockWindow<flui_platform::testing::mock_window::Over>>,
    /// How many gesture-geometry queries the window took.
    calls: Rc<Cell<usize>>,
    /// A clock the next queries advance, and by how much, while they read.
    query_time: Rc<RefCell<Option<(flui_foundation::ManualClock, std::time::Duration)>>>,
    /// The next query panics.
    panic_next: Rc<Cell<bool>>,
}

impl ScriptedGeometry {
    /// Answers `answer` and reports itself on `display`.
    fn new(answer: GeometryAnswer, display: Option<flui_platform::DisplayId>) -> Self {
        let calls = Rc::new(Cell::new(0));
        let query_time = Rc::new(RefCell::new(
            None::<(flui_foundation::ManualClock, std::time::Duration)>,
        ));
        let panic_next = Rc::new(Cell::new(false));
        let observed = (
            Rc::clone(&calls),
            Rc::clone(&query_time),
            Rc::clone(&panic_next),
        );
        let window = flui_platform::testing::MockWindow::over(Rc::clone(
            crate::owner_publication::window().window(),
        ))
        .with_gesture_geometry(answer)
        .with_observer(move |call| {
            if !matches!(call, flui_platform::testing::WindowCall::GestureGeometry) {
                return;
            }
            let (calls, query_time, panic_next) = &observed;
            calls.set(calls.get() + 1);
            assert!(
                !panic_next.replace(false),
                "scripted geometry query failure"
            );
            let query_time = query_time.borrow().clone();
            if let Some((clock, duration)) = query_time {
                clock.advance(duration);
            }
        });
        window.set_display(display);
        Self {
            window: Rc::new(window),
            calls,
            query_time,
            panic_next,
        }
    }

    /// The window as the presentation holds it.
    fn platform(&self) -> Rc<dyn flui_platform::PlatformWindow> {
        Rc::clone(&self.window) as Rc<dyn flui_platform::PlatformWindow>
    }

    /// Answers `answer` to the queries that begin from now on.
    fn set_answer(&self, answer: GeometryAnswer) {
        self.window.set_gesture_geometry(answer);
    }
}

/// Geometry belongs to the display a presentation is on: a move to a display
/// of equal or different scale re-reads it for new contacts, while a contact
/// admitted before the move keeps its snapshot.
fn gesture_values_follow_the_presentation_display() {
    use flui_foundation::{
        ManualClock, MonotonicClock,
        geometry::{DevicePixelRatio, Offset},
    };
    use flui_interaction::{
        events::PointerKind,
        testing::input::{pointer_down, pointer_move, pointer_up},
    };
    use flui_platform::{
        DisplayId, DisplayKey, DisplayRegistry, Distance, GestureGeometry, PlatformInput,
    };
    use std::sync::{Arc, atomic::AtomicBool};
    let registry = DisplayRegistry::new();
    let display_id = |key: u64| -> DisplayId {
        registry
            .mint(&DisplayKey::Injected(key))
            .expect("display id")
    };

    let geometry = |ratio: f64, slop: f64| {
        Ok(Some(
            GestureGeometry::new(DevicePixelRatio::try_new(ratio).expect("ratio"))
                .with_touch_slop(Distance::try_new(slop).expect("distance")),
        ))
    };
    let owner = OwnerHost::new();
    let clock = ManualClock::new();
    let window = ScriptedGeometry::new(geometry(1.0, 2.0), Some(display_id(1)));
    let runtime = UiRuntime::try_new(
        flui_runtime::presentation::PresentationWindow::new(window.platform(), None),
        1.0,
        flui_runtime::ui_runtime::RuntimeHostServices::new(
            Arc::new(|| {}),
            Arc::new(AtomicBool::new(false)),
            &flui_painting::FontCollection::new(),
            flui_scheduler::ClockSource::Manual(clock.clone()),
        ),
    )
    .expect("runtime");
    let taps = Rc::new(Cell::new(0));
    let output = taps.clone();
    runtime
        .attach_root_widget(
            &flui_widgets::GestureDetector::new()
                .on_tap(move |_| output.set(output.get() + 1))
                .child(flui_widgets::ColoredBox::new(
                    flui_painting::styling::Color::RED,
                )),
        )
        .expect("mount");
    let address = owner
        .publication(owner.prepare_runtime(runtime))
        .expect("publish")
        .commit();
    let size = Rc::new(Cell::new((800, 600)));
    let effects = Effects {
        address,
        sink: RefCell::new(Sink {
            size: size.clone(),
            submitted: 0,
            paragraphs: Vec::new(),
        }),
        size,
        frame_time: Cell::new(clock.now()),
        trace: RefCell::new(Vec::new()),
        expects_present: Cell::new(None),
        owner: owner.clone(),
        burst: Cell::new(false),
        native_sizes: RefCell::new(Vec::new()),
        fail_resize: Cell::new(false),
        fail_tail: Cell::new(false),
        geometry_gate: RefCell::new(None),
        accepted_at_turn_end: RefCell::default(),
    };
    owner
        .frame_dispatcher(address)
        .expect("frames")
        .deliver(crate::VSYNC, &effects)
        .expect("layout");
    let target = owner.presentation_dispatcher(address).expect("input");
    let send = |event| {
        target
            .input(PlatformInput::Pointer(event), &effects)
            .expect("input");
    };
    let start = Offset::new(40.0, 40.0);
    let drifted = Offset::new(45.0, 40.0);
    let tap = || {
        send(pointer_down(start, PointerKind::Touch).expect("down"));
        send(pointer_move(drifted, PointerKind::Touch).expect("move"));
        send(pointer_up(drifted, PointerKind::Touch).expect("up"));
    };
    let move_to = |display: u64, answer| {
        window.window.set_display(Some(display_id(display)));
        window.set_answer(answer);
    };
    tap();
    assert_eq!(taps.get(), 0, "display 1's 2px slop rejects a 5px drift");

    // Equal scale: only the display identity changes.
    send(pointer_down(start, PointerKind::Touch).expect("held across the move"));
    move_to(2, geometry(1.0, 10.0));
    target
        .observe(WindowObservation::Moved, &effects)
        .expect("moved");
    send(pointer_move(drifted, PointerKind::Touch).expect("move"));
    send(pointer_up(drifted, PointerKind::Touch).expect("up"));
    assert_eq!(
        taps.get(),
        0,
        "the active contact keeps display 1's snapshot"
    );
    tap();
    assert_eq!(taps.get(), 1, "a new contact reads display 2's 10px slop");

    // A move within one display re-reads nothing.
    let calls = window.calls.get();
    target
        .observe(WindowObservation::Moved, &effects)
        .expect("moved within the display");
    assert_eq!(
        window.calls.get(),
        calls,
        "no query while the display is unchanged"
    );

    // Different scale: the display and its pixel context change together.
    move_to(3, geometry(2.0, 2.0));
    target
        .observe(
            WindowObservation::Metrics(crate::window_metrics(800.0, 600.0, 2.0)),
            &effects,
        )
        .expect("moved to a denser display");
    tap();
    assert_eq!(
        taps.get(),
        1,
        "display 3's 2px slop applies at its own scale"
    );
    owner.shutdown(&effects);
}

/// The window state a host publishes: its content moves with `position`, a
/// point of `display`.
struct MovingWindow {
    display: flui_platform::DisplayId,
    position: std::cell::Cell<(
        flui_foundation::geometry::Point<f64>,
        flui_platform::WindowRevision,
    )>,
    /// What the window honours, published once when it was made.
    capabilities: flui_platform::WindowCapabilities,
}

/// [`MovingWindow`] shared with the test that moves it.
struct SharedControl(std::rc::Rc<MovingWindow>);

impl flui_platform::WindowControl for SharedControl {
    fn state(&self) -> flui_platform::WindowState {
        let (position, revision) = self.0.position.get();
        let size = Size::new(40.0, 40.0);
        let mut state = flui_platform::WindowState::new(
            flui_platform::WindowGeometry::try_new(
                Some(
                    flui_platform::WindowPosition::try_new(self.0.display, position)
                        .expect("a finite position"),
                ),
                size,
            )
            .expect("a finite rectangle"),
            flui_platform::WindowExtent::try_new(size).expect("a finite size"),
        );
        state.revision = revision;
        state.capabilities = self.0.capabilities;
        state
    }
    fn submit(
        &self,
        command: flui_platform::WindowCommand,
    ) -> Result<(), flui_platform::SubmitError> {
        command.admit(&self.0.capabilities).map(drop)?;
        Ok(())
    }
    fn request_close(&self, _asker: flui_platform::CloseAsker) {}
}

/// Input regions survive a failing backend: a frame whose hand-off panics
/// still commits them, a move whose gesture-geometry refresh panics still
/// re-sends them, and a move whose re-send panics still reaches the window's
/// state subscribers and the recording, with the regions kept for the next.
fn a_failed_move_keeps_its_regions_subscribers_and_row() {
    use flui_foundation::geometry::Point;
    use flui_platform::WindowRevision;
    use flui_runtime::{HostInput, InputRecord};
    use std::sync::{Arc, atomic::AtomicBool};

    // The next input-region hand-off panics once it recorded its regions; the next state query
    // panics, failing the gesture-geometry refresh.
    let panic_regions = Rc::new(Cell::new(false));
    let panic_display = Rc::new(Cell::new(false));
    let window = Rc::new(
        flui_platform::testing::MockWindow::over(Rc::clone(
            crate::owner_publication::window().window(),
        ))
        .taking_input_regions()
        .with_observer({
            let (panic_regions, panic_display) =
                (Rc::clone(&panic_regions), Rc::clone(&panic_display));
            move |call| match call {
                flui_platform::testing::WindowCall::State => assert!(
                    !panic_display.replace(false),
                    "scripted display query failure"
                ),
                flui_platform::testing::WindowCall::SetInputRegions(_) => assert!(
                    !panic_regions.replace(false),
                    "scripted input-region failure"
                ),
                _ => {}
            }
        }),
    );
    let mut runtime = UiRuntime::try_new(
        flui_runtime::presentation::PresentationWindow::new(window.clone(), None),
        1.0,
        flui_runtime::ui_runtime::RuntimeHostServices::new(
            Arc::new(|| {}),
            Arc::new(AtomicBool::new(false)),
            &flui_painting::FontCollection::new(),
            flui_scheduler::ClockSource::Platform,
        ),
    )
    .expect("runtime");
    let control = Rc::new(MovingWindow {
        display: flui_platform::DisplayRegistry::new()
            .mint(&flui_platform::DisplayKey::Injected(1))
            .expect("a fresh registry has ids"),
        position: std::cell::Cell::new((Point::new(0.0, 0.0), WindowRevision::ZERO)),
        capabilities: flui_platform::WindowCapabilities::NONE
            .publish()
            .expect("the process has publications left"),
    });
    let source = flui_view::__runtime::WindowSource::new(SharedControl(Rc::clone(&control)));
    let delivered = Rc::new(Cell::new(0));
    let (_, _subscription) = {
        let delivered = Rc::clone(&delivered);
        source
            .handle()
            .subscribe(move |_| delivered.set(delivered.get() + 1))
            .expect("open window")
    };
    let id = runtime.presentation_id();
    assert!(runtime.install_window(id, source));
    runtime
        .attach_root_widget(&flui_widgets::SystemGestureExclusion::new().child(
            flui_widgets::ColoredBox::new(flui_painting::styling::Color::RED),
        ))
        .expect("mount");
    struct Sink;
    impl FrameSink for Sink {
        fn surface_size(&mut self) -> (u32, u32) {
            (40, 40)
        }
        fn submit(
            &mut self,
            _epoch: flui_foundation::FrameEpoch,
            _: flui_layer::ScenePublication,
        ) -> SubmitVerdict {
            SubmitVerdict::Presented
        }
    }
    let address = PresentationAddress {
        ui_runtime_id: runtime.id(),
        presentation_id: id,
    };
    let fail_next_regions = || panic_regions.set(true);
    // The frame's own hand-off fails: its regions are committed anyway.
    fail_next_regions();
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        runtime.pump(
            &mut flui_runtime::pump::SampledClock(web_time::Instant::now()),
            &mut Sink,
        )
    }));
    let sent = || {
        window
            .input_regions()
            .iter()
            .map(Vec::len)
            .collect::<Vec<_>>()
    };
    assert_eq!(sent(), [1], "the frame handed off one exclusion region");
    runtime.apply_window_observation(address, WindowObservation::Moved, &|_| {});
    assert_eq!(
        sent(),
        [1, 1],
        "a failed frame hand-off still committed its region"
    );

    // The gesture-geometry refresh fails: the regions follow the move anyway.
    panic_display.set(true);
    let moved = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        runtime.apply_window_observation(address, WindowObservation::Moved, &|_| {});
    }));
    assert!(moved.is_err(), "the refresh failure resumes");
    assert_eq!(
        sent(),
        [1, 1, 1],
        "a failed geometry refresh still re-sends the regions"
    );

    let rows = Rc::new(RefCell::new(Vec::new()));
    let tap = runtime
        .input_taps()
        .install({
            let rows = Rc::clone(&rows);
            move |record: &InputRecord| {
                if let InputRecord::Input(row) = record
                    && let HostInput::Window(observation) = row.input
                {
                    rows.borrow_mut().push(format!("{observation:?}"));
                }
            }
        })
        .expect("registration");
    let (_, revision) = control.position.get();
    control
        .position
        .set((Point::new(100.0, 0.0), revision.next().expect("revision")));
    fail_next_regions();
    let moved = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        runtime.apply_window_observation(address, WindowObservation::State, &|_| {});
    }));
    assert!(moved.is_err(), "the backend's failure resumes");
    assert_eq!(
        delivered.get(),
        1,
        "the subscribers received the moved state"
    );
    assert_eq!(*rows.borrow(), ["Moved"], "the recording kept the move");

    runtime.apply_window_observation(address, WindowObservation::Moved, &|_| {});
    assert_eq!(
        sent(),
        [1, 1, 1, 1, 1],
        "the next move hands the backend the committed region again"
    );
    tap.finish().expect("complete recording");
}

fn native_geometry_controls_admission_and_retries_without_a_frame() {
    use flui_foundation::{
        ManualClock, MonotonicClock,
        geometry::{DevicePixelRatio, Offset},
    };
    use flui_interaction::{
        events::PointerKind,
        testing::input::{pointer_down, pointer_move, pointer_up},
    };
    use flui_platform::{
        Distance, GestureGeometry, PlatformInput, PreferenceQueryError, SystemPreferences,
    };
    use std::{
        sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        },
        time::Duration,
    };
    let owner = OwnerHost::new();
    let clock = ManualClock::new();
    let window = Rc::new(ScriptedGeometry::new(
        Ok(Some(
            GestureGeometry::new(DevicePixelRatio::try_new(1.0).expect("ratio"))
                .with_touch_slop(Distance::try_new(2.0).expect("distance")),
        )),
        None,
    ));
    let runtime = UiRuntime::try_new(
        flui_runtime::presentation::PresentationWindow::new(window.platform(), None),
        1.0,
        flui_runtime::ui_runtime::RuntimeHostServices::new(
            Arc::new(|| {}),
            Arc::new(AtomicBool::new(false)),
            &flui_painting::FontCollection::new(),
            flui_scheduler::ClockSource::Manual(clock.clone()),
        ),
    )
    .expect("runtime");
    let driver = runtime.owner_frame().async_driver();
    let scheduler = runtime.scheduler().clone();
    let taps = Rc::new(Cell::new(0));
    let output = taps.clone();
    let holds = Rc::new(Cell::new(0));
    let held = holds.clone();
    runtime
        .attach_root_widget(
            &flui_widgets::GestureDetector::new()
                .on_tap(move |_| output.set(output.get() + 1))
                .on_long_press(move |_| held.set(held.get() + 1))
                .child(flui_widgets::ColoredBox::new(
                    flui_painting::styling::Color::RED,
                )),
        )
        .expect("mount");
    let address = owner
        .publication(owner.prepare_runtime(runtime))
        .expect("publish")
        .commit();
    let size = Rc::new(Cell::new((800, 600)));
    let effects = Effects {
        address,
        sink: RefCell::new(Sink {
            size: size.clone(),
            submitted: 0,
            paragraphs: Vec::new(),
        }),
        size,
        frame_time: Cell::new(clock.now()),
        trace: RefCell::new(Vec::new()),
        expects_present: Cell::new(None),
        owner: owner.clone(),
        burst: Cell::new(false),
        native_sizes: RefCell::new(Vec::new()),
        fail_resize: Cell::new(false),
        fail_tail: Cell::new(false),
        geometry_gate: RefCell::new(None),
        accepted_at_turn_end: RefCell::default(),
    };
    owner
        .frame_dispatcher(address)
        .expect("frames")
        .deliver(crate::VSYNC, &effects)
        .expect("layout");
    let target = owner.presentation_dispatcher(address).expect("input");
    let tap = || {
        for event in [
            pointer_down(Offset::new(40.0, 40.0), PointerKind::Touch).expect("down"),
            pointer_move(Offset::new(45.0, 40.0), PointerKind::Touch).expect("move"),
            pointer_up(Offset::new(45.0, 40.0), PointerKind::Touch).expect("up"),
        ] {
            target
                .input(PlatformInput::Pointer(event), &effects)
                .expect("input");
        }
    };
    tap();
    assert_eq!(
        taps.get(),
        0,
        "first presentation admission uses native geometry before any host revision"
    );
    owner
        .update_preferences(SystemPreferences::default(), &effects)
        .expect("preferences");
    window.set_answer(Err(PreferenceQueryError::Unsupported(
        flui_platform::Unsupported::new(flui_platform::UnsupportedReason::Unavailable),
    )));
    owner
        .update_preferences(
            SystemPreferences::default().with_high_contrast(true),
            &effects,
        )
        .expect("failed query barrier");
    tap();
    assert_eq!(
        taps.get(),
        0,
        "same-context failure retains accepted geometry"
    );
    let deadline = owner.next_wake().expect("deadline").expect("retry debt");
    let before = window.calls.get();
    window.set_answer(Ok(None));
    clock.advance(deadline.duration_since(clock.now()) + Duration::from_millis(1));
    owner
        .runtime_dispatcher(address.ui_runtime_id)
        .expect("background authority")
        .deliver(flui_runtime::owner::RuntimeOperation::Background, &effects)
        .expect("background owner service");
    assert_eq!(window.calls.get(), before + 1);
    assert_eq!(owner.next_wake().expect("settled deadline"), None);
    tap();
    assert_eq!(
        taps.get(),
        1,
        "accepted absence restores baseline for the next admission"
    );
    assert_eq!(
        effects.sink.borrow().submitted,
        1,
        "query retry does not submit a frame"
    );

    let geometry = |ratio, slop| {
        Some(
            GestureGeometry::new(DevicePixelRatio::try_new(ratio).expect("ratio"))
                .with_touch_slop(Distance::try_new(slop).expect("distance")),
        )
    };
    window.set_answer(Ok(geometry(1.0, 2.0)));
    owner
        .update_preferences(SystemPreferences::default(), &effects)
        .expect("restored native geometry");
    target
        .input(
            PlatformInput::Pointer(
                pointer_down(Offset::new(40.0, 40.0), PointerKind::Touch).expect("down"),
            ),
            &effects,
        )
        .expect("retained contact");
    window.set_answer(Err(PreferenceQueryError::Unsupported(
        flui_platform::Unsupported::new(flui_platform::UnsupportedReason::Unavailable),
    )));
    target
        .observe(
            WindowObservation::Metrics(crate::window_metrics(800.0, 600.0, 2.0)),
            &effects,
        )
        .expect("accepted new DPI");
    for event in [
        pointer_move(Offset::new(45.0, 40.0), PointerKind::Touch).expect("move"),
        pointer_up(Offset::new(45.0, 40.0), PointerKind::Touch).expect("up"),
    ] {
        target
            .input(PlatformInput::Pointer(event), &effects)
            .expect("retained terminal");
    }
    assert_eq!(
        taps.get(),
        1,
        "old active contact retains the accepted DPI1 threshold"
    );
    tap();
    assert_eq!(
        taps.get(),
        2,
        "fresh contact uses baseline after DPI2 query failure"
    );
    target
        .input(
            PlatformInput::Pointer(
                pointer_down(Offset::new(40.0, 40.0), PointerKind::Touch).expect("down"),
            ),
            &effects,
        )
        .expect("fallback admission");
    window.set_answer(Ok(geometry(2.0, 1.0)));
    let due = owner.next_wake().expect("wake").expect("query retry");
    clock.advance(due.duration_since(clock.now()) + Duration::from_millis(1));
    owner
        .runtime_dispatcher(address.ui_runtime_id)
        .expect("background")
        .deliver(flui_runtime::owner::RuntimeOperation::Background, &effects)
        .expect("retry");
    for event in [
        pointer_move(Offset::new(45.0, 40.0), PointerKind::Touch).expect("move"),
        pointer_up(Offset::new(45.0, 40.0), PointerKind::Touch).expect("up"),
    ] {
        target
            .input(PlatformInput::Pointer(event), &effects)
            .expect("fallback terminal");
    }
    assert_eq!(
        taps.get(),
        3,
        "already admitted fallback contact survives successful refresh"
    );
    tap();
    assert_eq!(
        taps.get(),
        3,
        "next contact adopts exact DPI2 native threshold"
    );

    window.set_answer(Ok(geometry(1.0, 100.0)));
    owner
        .update_preferences(
            SystemPreferences::default().with_high_contrast(true),
            &effects,
        )
        .expect("query returned geometry for another context");
    tap();
    assert_eq!(
        taps.get(),
        3,
        "successful foreign-DPI reading cannot replace accepted native geometry"
    );
    assert!(
        owner.next_wake().expect("foreign context wake").is_some(),
        "wrong-DPI output remains a bounded query obligation"
    );

    window.set_answer(Ok(geometry(2.0, f64::MAX)));
    owner
        .update_preferences(
            SystemPreferences::default()
                .with_high_contrast(true)
                .with_gestures(
                    flui_platform::GesturePreferences::default()
                        .with_long_press_timeout(Duration::from_millis(10)),
                ),
            &effects,
        )
        .expect("finite maximum native observation");
    assert_eq!(
        owner.next_wake().expect("successful query acknowledged"),
        None,
        "successful native query creates no retry debt"
    );
    tap();
    assert_eq!(
        taps.get(),
        4,
        "runtime's equal touch tiers admit the finite maximum without inventing overflow"
    );
    target
        .input(
            PlatformInput::Pointer(
                pointer_down(Offset::new(40.0, 40.0), PointerKind::Touch).expect("down"),
            ),
            &effects,
        )
        .expect("latest timing admission");
    clock.advance(Duration::from_millis(20));
    effects.frame_time.set(
        clock
            .now()
            .checked_sub(Duration::from_millis(16))
            .expect("advanced frame clock"),
    );
    owner
        .frame_dispatcher(address)
        .expect("frames")
        .deliver(crate::VSYNC, &effects)
        .expect("real hold deadline frame");
    assert_eq!(
        holds.get(),
        1,
        "native geometry publication preserves latest accepted timing"
    );
    target
        .input(
            PlatformInput::Pointer(
                pointer_up(Offset::new(40.0, 40.0), PointerKind::Touch).expect("up"),
            ),
            &effects,
        )
        .expect("hold terminal");
    window.set_answer(Ok(None));
    owner
        .update_preferences(SystemPreferences::default(), &effects)
        .expect("healthy following barrier");
    tap();
    assert_eq!(
        taps.get(),
        5,
        "a subsequent accepted absence restores baseline after maximum native geometry"
    );

    let submissions_before_retries = effects.sink.borrow().submitted;
    window.set_answer(Err(PreferenceQueryError::Unsupported(
        flui_platform::Unsupported::new(flui_platform::UnsupportedReason::Unavailable),
    )));
    owner
        .update_preferences(
            SystemPreferences::default().with_high_contrast(true),
            &effects,
        )
        .expect("bounded failure");
    let background = owner
        .runtime_dispatcher(address.ui_runtime_id)
        .expect("background");
    for delay in [100, 200, 400, 800, 1000, 1000] {
        let before = window.calls.get();
        let due = owner.next_wake().expect("wake").expect("retry");
        assert_eq!(
            due.duration_since(clock.now()),
            Duration::from_millis(delay)
        );
        background
            .deliver(flui_runtime::owner::RuntimeOperation::Background, &effects)
            .expect("early turn");
        assert_eq!(window.calls.get(), before, "early owner turn never spins");
        clock.advance(Duration::from_millis(delay));
        background
            .deliver(flui_runtime::owner::RuntimeOperation::Background, &effects)
            .expect("due turn");
        assert_eq!(
            window.calls.get(),
            before + 1,
            "one due query per presentation per turn"
        );
    }
    assert_eq!(
        effects.sink.borrow().submitted,
        submissions_before_retries,
        "failure recovery produces no synthetic frames"
    );
    *window.query_time.borrow_mut() = Some((clock.clone(), Duration::from_millis(1200)));
    let before_slow = window.calls.get();
    let due = owner.next_wake().expect("wake").expect("retry");
    clock.advance(due.duration_since(clock.now()));
    background
        .deliver(flui_runtime::owner::RuntimeOperation::Background, &effects)
        .expect("slow failed query");
    assert_eq!(
        window.calls.get(),
        before_slow + 1,
        "a slow getter cannot consume two attempts in one owner turn"
    );
    *window.query_time.borrow_mut() = None;
    let before_gate = window.calls.get();
    let due = owner.next_wake().expect("wake").expect("retry");
    clock.advance(due.duration_since(clock.now()));
    *effects.geometry_gate.borrow_mut() = Some(clock.clone());
    owner
        .frame_dispatcher(address)
        .expect("normal frame")
        .deliver(crate::VSYNC, &effects)
        .expect("slow native gate then normal pump");
    assert_eq!(
        window.calls.get(),
        before_gate + 1,
        "native before-gate drain and frame pump share one structural attempt budget even after deadline passes"
    );
    window.panic_next.set(true);
    effects.fail_tail.set(true);
    let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        owner
            .update_preferences(SystemPreferences::default(), &effects)
            .expect("panicking query barrier");
    }))
    .expect_err("the completion hook's own failure leaves the turn");
    // The getter's failure is the operation's: contained and reported
    // (ADR-0258 §1). The host's completion hook failing after it is the one
    // that leaves.
    assert_eq!(
        failure.downcast_ref::<&str>(),
        Some(&"owner completion failure")
    );
    assert!(
        !effects.fail_tail.get(),
        "the owner completion ran after the contained query failure"
    );
    window.set_answer(Ok(geometry(2.0, 2.0)));
    let before_recovery = window.calls.get();
    let due = owner
        .next_wake()
        .expect("wake after containment")
        .expect("accepted retry survives panic");
    clock.advance(due.duration_since(clock.now()));
    background
        .deliver(flui_runtime::owner::RuntimeOperation::Background, &effects)
        .expect("next operation recovers after panic");
    assert_eq!(
        window.calls.get(),
        before_recovery + 1,
        "unwinding resets the owner turn budget for recovery"
    );
    let before_tap = taps.get();
    tap();
    assert_eq!(
        taps.get(),
        before_tap,
        "recovered native threshold reaches actual next admission"
    );

    let sibling = crate::owner_publication::runtime();
    let sibling_driver = sibling.owner_frame().async_driver();
    let sibling_address = owner
        .publication(owner.prepare_runtime(sibling))
        .expect("publish independent sibling")
        .commit();
    let sibling_turn = owner
        .runtime_dispatcher(sibling_address.ui_runtime_id)
        .expect("sibling background authority");
    scheduler.handle_app_lifecycle_state_change(flui_scheduler::AppLifecycleState::Hidden);
    let frames_before = scheduler.frame_count();
    let submissions_before = effects.sink.borrow().submitted;
    let retry_deadline = || {
        let deadline = Rc::new(Cell::new(None));
        let observed = Rc::clone(&deadline);
        target
            .test_callback(
                Box::new(move |runtime| observed.set(runtime.next_wake())),
                &effects,
            )
            .expect("observe the affected runtime's public wake deadline");
        deadline
            .get()
            .expect("affected runtime retains geometry retry debt")
    };
    for hook_present in [false, true] {
        let wakes = Arc::new(AtomicUsize::new(0));
        scheduler.set_on_frame_scheduled(None);
        if hook_present {
            let observed = Arc::clone(&wakes);
            scheduler.set_on_frame_scheduled(Some(Arc::new(move || {
                observed.fetch_add(1, Ordering::SeqCst);
            })));
        }
        window.set_answer(Err(PreferenceQueryError::Unsupported(
            flui_platform::Unsupported::new(flui_platform::UnsupportedReason::Unavailable),
        )));
        owner
            .update_preferences(
                SystemPreferences::default().with_high_contrast(!hook_present),
                &effects,
            )
            .expect("create real geometry retry debt");
        let due = retry_deadline();
        clock.advance(due.duration_since(clock.now()));
        let calls_before = window.calls.get();
        let polls = Rc::new(Cell::new(0));
        let observed_polls = Rc::clone(&polls);
        let observed_window = Rc::clone(&window);
        let task = driver.spawn_local(Box::pin(std::future::poll_fn(move |ctx| {
            assert_eq!(
                observed_window.calls.get(),
                calls_before + 2,
                "successful runtime geometry preparation precedes the first ready poll"
            );
            observed_polls.set(observed_polls.get() + 1);
            if observed_polls.get() == 1 {
                ctx.waker().wake_by_ref();
                std::task::Poll::Pending
            } else {
                std::task::Poll::Ready(())
            }
        })));
        let wake_before = wakes.load(Ordering::SeqCst);
        window.panic_next.set(true);
        // The native preparation's failure is the operation's, contained
        // by the owner (ADR-0258 §1).
        background
            .deliver(flui_runtime::owner::RuntimeOperation::Background, &effects)
            .expect("actual host background pump");
        assert_eq!(
            polls.get(),
            0,
            "failed preparation leaves the ready future unpolled"
        );
        assert_eq!(driver.pending_task_count(), 1);
        assert!(
            scheduler.is_frame_scheduled(),
            "failure preserves accepted task delivery"
        );
        if hook_present {
            assert!(
                wakes.load(Ordering::SeqCst) > wake_before,
                "failed admitted preparation retries real hook delivery"
            );
        }
        let replacement_wakes = Arc::new(AtomicUsize::new(0));
        let observed = Arc::clone(&replacement_wakes);
        scheduler.set_on_frame_scheduled(Some(Arc::new(move || {
            observed.fetch_add(1, Ordering::SeqCst);
        })));
        if !hook_present {
            assert!(
                replacement_wakes.load(Ordering::SeqCst) > 0,
                "installing a missing hook pays retained delivery debt"
            );
        }

        let sibling_ran = Rc::new(Cell::new(false));
        let observed = Rc::clone(&sibling_ran);
        let sibling_task = sibling_driver.spawn_local(Box::pin(async move {
            observed.set(true);
        }));
        sibling_turn
            .deliver(flui_runtime::owner::RuntimeOperation::Background, &effects)
            .expect("sibling progresses after another runtime's preparation failure");
        assert!(sibling_ran.get());
        assert!(!sibling_task.is_cancelled());
        assert_eq!(
            polls.get(),
            0,
            "sibling execution cannot poll this runtime's task"
        );

        window.set_answer(Ok(geometry(2.0, 2.0)));
        let due = retry_deadline();
        clock.advance(due.duration_since(clock.now()));
        let wake_before = replacement_wakes.load(Ordering::SeqCst);
        background
            .deliver(flui_runtime::owner::RuntimeOperation::Background, &effects)
            .expect("successful geometry preparation and one ready batch");
        assert_eq!(polls.get(), 1, "self-wake belongs to a later batch");
        assert_eq!(driver.pending_task_count(), 1);
        assert!(
            replacement_wakes.load(Ordering::SeqCst) > wake_before,
            "self-wake delivers a real next background opportunity"
        );
        assert!(
            scheduler.is_frame_scheduled(),
            "the self-wake survives the first batch"
        );
        let taps_before = taps.get();
        tap();
        assert_eq!(
            taps.get(),
            taps_before,
            "geometry prepared before polling reaches the actual gesture consumer"
        );
        background
            .deliver(flui_runtime::owner::RuntimeOperation::Background, &effects)
            .expect("next background batch completes the self-waking task");
        assert_eq!(polls.get(), 2);
        assert_eq!(driver.pending_task_count(), 0);
        assert!(!task.is_cancelled());
        assert_eq!(
            scheduler.frame_count(),
            frames_before,
            "background recovery fabricates no frame"
        );
        assert_eq!(effects.sink.borrow().submitted, submissions_before);
        assert!(
            !scheduler.frames_enabled(),
            "background progress does not enable visual frames"
        );
    }
    window.set_answer(Err(PreferenceQueryError::Unsupported(
        flui_platform::Unsupported::new(flui_platform::UnsupportedReason::Unavailable),
    )));
    owner
        .update_preferences(
            SystemPreferences::default().with_high_contrast(true),
            &effects,
        )
        .expect("debt before close");
    let before = window.calls.get();
    target.close(&effects).expect("close with pending retry");
    clock.advance(Duration::from_secs(2));
    sibling_turn
        .deliver(flui_runtime::owner::RuntimeOperation::Background, &effects)
        .expect("closing the failed presentation leaves its sibling live");
    owner
        .presentation_dispatcher(sibling_address)
        .expect("surviving sibling")
        .close(&effects)
        .expect("close surviving sibling");
    assert_eq!(owner.next_wake().expect("closed deadlines"), None);
    assert_eq!(
        window.calls.get(),
        before,
        "retired address cannot retry its query"
    );
    owner.shutdown(&effects);
}

fn wheel_preferences_reach_the_next_mounted_input() {
    use flui_platform::input::pointer::{
        PointerEvent, PointerId, PointerKind, PointerPosition, PointerSource, ScrollDelta,
        ScrollEvent, ScrollUnit,
    };
    use flui_platform::{EventTime, PlatformInput, SystemPreferences, WheelPreferences, WheelStep};

    for authored_gestures in [false, true] {
        let owner = OwnerHost::new();
        let runtime = crate::owner_publication::runtime();
        let scroll = flui_widgets::ScrollController::new();
        runtime
            .attach_root_widget(&NestedWheelScroll {
                authored_gestures,
                child: flui_widgets::SingleChildScrollView::new()
                    .controller(scroll.clone())
                    .child(flui_widgets::SizedBox::new(800.0, 5000.0)),
            })
            .expect("mount scroll consumer");
        let address = owner
            .publication(owner.prepare_runtime(runtime))
            .expect("publish")
            .commit();
        let size = Rc::new(Cell::new((800, 600)));
        let effects = Effects {
            address,
            sink: RefCell::new(Sink {
                size: Rc::clone(&size),
                submitted: 0,
                paragraphs: Vec::new(),
            }),
            size,
            frame_time: Cell::new(web_time::Instant::now()),
            trace: RefCell::new(Vec::new()),
            expects_present: Cell::new(None),
            owner: owner.clone(),
            burst: Cell::new(false),
            native_sizes: RefCell::new(Vec::new()),
            fail_resize: Cell::new(false),
            fail_tail: Cell::new(false),
            geometry_gate: RefCell::new(None),
            accepted_at_turn_end: RefCell::default(),
        };
        owner
            .frame_dispatcher(address)
            .expect("frame")
            .deliver(crate::VSYNC, &effects)
            .expect("mount frame");
        owner
            .update_preferences(
                SystemPreferences::default()
                    .with_wheel(WheelPreferences::default().with_vertical(WheelStep::Lines(3))),
                &effects,
            )
            .expect("accept wheel settings");
        let input = owner.presentation_dispatcher(address).expect("input");
        let dispatch = |unit, distance| {
            let event = PointerEvent::Scroll(ScrollEvent::new(
                PointerSource::new(
                    PointerId::try_from(1_u64).expect("pointer"),
                    PointerKind::Mouse,
                ),
                EventTime::from_nanos(1),
                PointerPosition::try_new(flui_foundation::geometry::Point::new(100.0, 100.0))
                    .expect("point"),
                ScrollDelta::try_new(unit, 0.0, distance).expect("distance"),
            ));
            input
                .input(PlatformInput::Pointer(event), &effects)
                .expect("wheel input");
        };
        dispatch(ScrollUnit::Detents, 1.0);
        assert_eq!(
            scroll.pixels(),
            159.0,
            "three authored line distances before another frame"
        );
        for (label, preference, unit, distance, expected) in [
            (
                "disabled detent",
                WheelStep::Lines(0),
                ScrollUnit::Detents,
                1.0,
                0.0,
            ),
            (
                "translated lines bypass disable",
                WheelStep::Lines(0),
                ScrollUnit::Lines,
                2.0,
                106.0,
            ),
            (
                "translated lines bypass counts and page cap",
                WheelStep::Lines(50),
                ScrollUnit::Lines,
                20.0,
                1060.0,
            ),
            (
                "pixels bypass disable",
                WheelStep::Lines(0),
                ScrollUnit::Pixels,
                19.5,
                19.5,
            ),
            (
                "translated pages bypass disable",
                WheelStep::Lines(0),
                ScrollUnit::Pages,
                0.5,
                300.0,
            ),
            (
                "fractional line detent",
                WheelStep::Lines(4),
                ScrollUnit::Detents,
                0.25,
                53.0,
            ),
            (
                "fractional page detent",
                WheelStep::Page,
                ScrollUnit::Detents,
                0.25,
                150.0,
            ),
            (
                "large native line count uses page",
                WheelStep::Lines(50),
                ScrollUnit::Detents,
                1.0,
                600.0,
            ),
            (
                "fractional large native count",
                WheelStep::Lines(50),
                ScrollUnit::Detents,
                0.5,
                300.0,
            ),
            (
                "overflowing detent product refused",
                WheelStep::Lines(4),
                ScrollUnit::Detents,
                f64::MAX,
                0.0,
            ),
            (
                "healthy detent after refusal",
                WheelStep::Lines(4),
                ScrollUnit::Detents,
                0.25,
                53.0,
            ),
            (
                "overflowing translated line product refused",
                WheelStep::Lines(4),
                ScrollUnit::Lines,
                f64::MAX,
                0.0,
            ),
            (
                "healthy pixels after refusal",
                WheelStep::Lines(4),
                ScrollUnit::Pixels,
                12.0,
                12.0,
            ),
        ] {
            scroll.jump_to(0.0).expect("no build is running");
            owner
                .update_preferences(
                    SystemPreferences::default()
                        .with_wheel(WheelPreferences::default().with_vertical(preference)),
                    &effects,
                )
                .expect("accept next host preference");
            dispatch(unit, distance);
            assert_eq!(
                scroll.pixels(),
                expected,
                "{label}; authored gestures={authored_gestures}"
            );
        }
        scroll.jump_to(0.0).expect("no build is running");
        owner
            .update_preferences(SystemPreferences::default(), &effects)
            .expect("unknown observation");
        dispatch(ScrollUnit::Detents, 1.0);
        assert_eq!(
            scroll.pixels(),
            53.0,
            "unknown observation restores the authored fallback"
        );
        owner.shutdown(&effects);
    }
}

#[derive(Clone, StatelessView)]
struct NestedWheelScroll {
    authored_gestures: bool,
    child: flui_widgets::SingleChildScrollView,
}

impl StatelessView for NestedWheelScroll {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let scope = flui_view::environment::GestureArenaScope::new(
            flui_view::environment::GestureArenaScope::of(ctx),
            self.child.clone(),
        );
        if self.authored_gestures {
            scope.settings(flui_interaction::gesture::GestureSettings::default())
        } else {
            scope
        }
    }
}

#[derive(Clone, StatefulView)]
struct AuthoredGestureTiming {
    timeout: std::time::Duration,
    child: flui_widgets::GestureDetector,
}

struct AuthoredGestureTimingState {
    arena: Option<flui_interaction::gesture::GestureArena>,
}

impl flui_view::StatefulView for AuthoredGestureTiming {
    type State = AuthoredGestureTimingState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        AuthoredGestureTimingState { arena: None }
    }
}

impl flui_view::ViewState<AuthoredGestureTiming> for AuthoredGestureTimingState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.arena = Some(flui_view::environment::GestureArenaScope::of(ctx));
    }

    fn build(&self, view: &AuthoredGestureTiming, _: &dyn BuildContext) -> impl IntoView {
        flui_view::environment::GestureArenaScope::new(
            self.arena.as_ref().expect("mounted arena").clone(),
            view.child.clone(),
        )
        .settings(
            flui_interaction::gesture::GestureSettings::default()
                .with_long_press_timeout(view.timeout),
        )
    }
}

fn gesture_preferences_are_captured_in_input_order_before_a_frame() {
    use flui_foundation::{ManualClock, MonotonicClock, geometry::Offset};
    use flui_interaction::{
        events::PointerKind,
        testing::input::{pointer_down, pointer_up},
    };
    use flui_platform::{GesturePreferences, PlatformInput, SystemPreferences};
    use std::{sync::Arc, time::Duration};

    for (preferences_first, authored_timeout) in [
        (true, None),
        (false, None),
        (true, Some(Duration::from_millis(700))),
    ] {
        let owner = OwnerHost::new();
        let clock = ManualClock::new();
        let runtime = UiRuntime::try_new(
            crate::owner_publication::window(),
            1.0,
            flui_runtime::ui_runtime::RuntimeHostServices::new(
                Arc::new(|| {}),
                Arc::new(std::sync::atomic::AtomicBool::new(false)),
                &flui_painting::FontCollection::new(),
                flui_scheduler::ClockSource::Manual(clock.clone()),
            ),
        )
        .expect("manual-clock runtime");
        let calls = Rc::new(Cell::new(0));
        let activated = Rc::clone(&calls);
        let detector = flui_widgets::GestureDetector::new()
            .on_long_press(move |_| activated.set(activated.get() + 1))
            .child(flui_widgets::ColoredBox::new(
                flui_painting::styling::Color::RED,
            ));
        let root = authored_timeout.map_or_else(
            || detector.clone().boxed(),
            |timeout| {
                AuthoredGestureTiming {
                    timeout,
                    child: detector.clone(),
                }
                .boxed()
            },
        );
        runtime.attach_root_widget(&root).expect("attach detector");
        let address = owner
            .publication(owner.prepare_runtime(runtime))
            .expect("publish")
            .commit();
        let size = Rc::new(Cell::new((800, 600)));
        let effects = Effects {
            address,
            sink: RefCell::new(Sink {
                size: Rc::clone(&size),
                submitted: 0,
                paragraphs: Vec::new(),
            }),
            size,
            frame_time: Cell::new(clock.now()),
            trace: RefCell::new(Vec::new()),
            expects_present: Cell::new(None),
            owner: owner.clone(),
            burst: Cell::new(false),
            native_sizes: RefCell::new(Vec::new()),
            fail_resize: Cell::new(false),
            fail_tail: Cell::new(false),
            geometry_gate: RefCell::new(None),
            accepted_at_turn_end: RefCell::default(),
        };
        let frames = owner.frame_dispatcher(address).expect("frame dispatcher");
        let frame = |duration| {
            clock.advance(duration);
            effects.frame_time.set(
                clock
                    .now()
                    .checked_sub(Duration::from_millis(16))
                    .expect("advanced frame clock"),
            );
            frames.deliver(crate::VSYNC, &effects).expect("frame");
        };
        frame(Duration::from_millis(16));
        let target = owner
            .presentation_dispatcher(address)
            .expect("pointer dispatcher");
        let down = || {
            target
                .input(
                    PlatformInput::Pointer(
                        pointer_down(Offset::new(40.0, 40.0), PointerKind::Touch).expect("down"),
                    ),
                    &effects,
                )
                .expect("deliver down")
        };
        let up = || {
            target
                .input(
                    PlatformInput::Pointer(
                        pointer_up(Offset::new(40.0, 40.0), PointerKind::Touch).expect("up"),
                    ),
                    &effects,
                )
                .expect("deliver up")
        };
        let preferences = SystemPreferences::default().with_gestures(
            GesturePreferences::default().with_long_press_timeout(Duration::from_millis(200)),
        );
        if !preferences_first {
            down();
        }
        owner
            .update_preferences(preferences, &effects)
            .expect("accepted gesture preference");
        if preferences_first {
            down();
        }
        // There is deliberately no frame between the preference and pointer commands.
        frame(Duration::from_millis(250));
        assert_eq!(
            calls.get(),
            usize::from(preferences_first && authored_timeout.is_none()),
            "new admission sees the preceding preference; existing admission and authored override retain policy"
        );
        frame(Duration::from_millis(500));
        assert_eq!(
            calls.get(),
            1,
            "the originally admitted hold eventually completes"
        );
        up();
        down();
        frame(Duration::from_millis(250));
        assert_eq!(
            calls.get(),
            if authored_timeout.is_some() { 1 } else { 2 },
            "fresh contact adopts the latest policy"
        );
        frame(Duration::from_millis(500));
        assert_eq!(calls.get(), 2);
        up();
        owner
            .update_preferences(SystemPreferences::default(), &effects)
            .expect("unknown observation");
        down();
        frame(Duration::from_millis(250));
        assert_eq!(
            calls.get(),
            2,
            "unknown observation restores the consumer baseline"
        );
        frame(Duration::from_millis(500));
        assert_eq!(calls.get(), 3);
        up();
        owner.shutdown(&effects);
    }
}

/// An authored scope below the host's observed touch-and-hold delay is raised
/// to it for new admissions, and follows the host when the floor goes away.
fn accessibility_floor_holds_under_an_authored_scope() {
    use flui_foundation::{ManualClock, MonotonicClock, geometry::Offset};
    use flui_interaction::{
        events::PointerKind,
        testing::input::{pointer_down, pointer_up},
    };
    use flui_platform::{GesturePreferences, PlatformInput, SystemPreferences};
    use std::{sync::Arc, time::Duration};

    let owner = OwnerHost::new();
    let clock = ManualClock::new();
    let runtime = UiRuntime::try_new(
        crate::owner_publication::window(),
        1.0,
        flui_runtime::ui_runtime::RuntimeHostServices::new(
            Arc::new(|| {}),
            Arc::new(std::sync::atomic::AtomicBool::new(false)),
            &flui_painting::FontCollection::new(),
            flui_scheduler::ClockSource::Manual(clock.clone()),
        ),
    )
    .expect("manual-clock runtime");
    let calls = Rc::new(Cell::new(0));
    let activated = Rc::clone(&calls);
    let root = AuthoredGestureTiming {
        timeout: Duration::from_millis(100),
        child: flui_widgets::GestureDetector::new()
            .on_long_press(move |_| activated.set(activated.get() + 1))
            .child(flui_widgets::ColoredBox::new(
                flui_painting::styling::Color::RED,
            )),
    };
    runtime.attach_root_widget(&root).expect("attach detector");
    let address = owner
        .publication(owner.prepare_runtime(runtime))
        .expect("publish")
        .commit();
    let size = Rc::new(Cell::new((800, 600)));
    let effects = Effects {
        address,
        sink: RefCell::new(Sink {
            size: Rc::clone(&size),
            submitted: 0,
            paragraphs: Vec::new(),
        }),
        size,
        frame_time: Cell::new(clock.now()),
        trace: RefCell::new(Vec::new()),
        expects_present: Cell::new(None),
        owner: owner.clone(),
        burst: Cell::new(false),
        native_sizes: RefCell::new(Vec::new()),
        fail_resize: Cell::new(false),
        fail_tail: Cell::new(false),
        geometry_gate: RefCell::new(None),
        accepted_at_turn_end: RefCell::default(),
    };
    let frames = owner.frame_dispatcher(address).expect("frame dispatcher");
    let frame = |duration| {
        clock.advance(duration);
        effects.frame_time.set(
            clock
                .now()
                .checked_sub(Duration::from_millis(16))
                .expect("advanced frame clock"),
        );
        frames.deliver(crate::VSYNC, &effects).expect("frame");
    };
    frame(Duration::from_millis(16));
    let target = owner
        .presentation_dispatcher(address)
        .expect("pointer dispatcher");
    let press = |event| {
        target
            .input(PlatformInput::Pointer(event), &effects)
            .expect("deliver pointer");
    };
    let at = Offset::new(40.0, 40.0);
    owner
        .update_preferences(
            SystemPreferences::default().with_gestures(
                GesturePreferences::default().with_long_press_timeout(Duration::from_millis(900)),
            ),
            &effects,
        )
        .expect("accepted touch-and-hold delay");
    press(pointer_down(at, PointerKind::Touch).expect("down"));
    frame(Duration::from_millis(500));
    assert_eq!(
        calls.get(),
        0,
        "authored 100ms is raised to the 900ms floor"
    );
    frame(Duration::from_millis(500));
    assert_eq!(calls.get(), 1);
    press(pointer_up(at, PointerKind::Touch).expect("up"));
    owner
        .update_preferences(SystemPreferences::default(), &effects)
        .expect("floor withdrawn");
    press(pointer_down(at, PointerKind::Touch).expect("down"));
    frame(Duration::from_millis(150));
    assert_eq!(calls.get(), 2, "without a floor the authored value applies");
    press(pointer_up(at, PointerKind::Touch).expect("up"));
    owner.shutdown(&effects);
}

fn preference_fanout_survives_a_failing_runtime() {
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };

    for (wake_fails, tail_fails) in [(false, false), (true, false), (false, true), (true, true)] {
        let owner = OwnerHost::new();
        let fail_wake = Arc::new(AtomicBool::new(false));
        let mut recipients = Vec::new();
        for index in 0..2 {
            let gate = Arc::clone(&fail_wake);
            let wakes = Arc::new(AtomicUsize::new(0));
            let requested = Arc::clone(&wakes);
            let runtime = crate::owner_publication::runtime_with_wake(Arc::new(move || {
                requested.fetch_add(1, Ordering::SeqCst);
                assert!(
                    !(index == 0 && gate.load(Ordering::Acquire)),
                    "preference wake failure"
                );
            }));
            let observed = Rc::default();
            runtime
                .attach_root_widget(&PreferenceReader(Rc::clone(&observed)))
                .expect("mount preference consumer");
            let address = owner
                .publication(owner.prepare_runtime(runtime))
                .expect("publish recipient")
                .commit();
            let size = Rc::new(Cell::new((800, 600)));
            let effects = Effects {
                address,
                sink: RefCell::new(Sink {
                    size: Rc::clone(&size),
                    submitted: 0,
                    paragraphs: Vec::new(),
                }),
                size,
                frame_time: Cell::new(web_time::Instant::now()),
                trace: RefCell::default(),
                expects_present: Cell::new(Some(true)),
                owner: owner.clone(),
                burst: Cell::new(false),
                native_sizes: RefCell::default(),
                fail_resize: Cell::new(false),
                fail_tail: Cell::new(false),
                geometry_gate: RefCell::new(None),
                accepted_at_turn_end: RefCell::default(),
            };
            owner
                .frame_dispatcher(address)
                .expect("recipient frame")
                .deliver(crate::VSYNC, &effects)
                .expect("initial consumer frame");
            assert_eq!(
                *observed.borrow(),
                [TextSizing::linear(1.0).expect("valid scale")]
            );
            wakes.store(0, Ordering::SeqCst);
            recipients.push((effects, observed, wakes));
        }
        fail_wake.store(wake_fails, Ordering::Release);
        recipients[0].0.fail_tail.set(tail_fails);
        let result = catch_unwind(AssertUnwindSafe(|| {
            owner
                .update_preferences(
                    flui_platform::SystemPreferences::default()
                        .with_text_scale(2.0)
                        .expect("valid preference"),
                    &recipients[0].0,
                )
                .expect("accept fanout");
        }));
        fail_wake.store(false, Ordering::Release);
        // A recipient's wake failing is its operation's failure, contained
        // (ADR-0258 §1); the host's completion hook failing leaves the turn.
        if tail_fails {
            let failure = result.expect_err("the completion hook's failure leaves the turn");
            assert_eq!(
                failure.downcast_ref::<&str>(),
                Some(&"owner completion failure")
            );
        } else {
            result.expect("a failing recipient's wake is contained");
        }
        owner.continue_work(&recipients[0].0);
        for (effects, observed, wakes) in &recipients {
            assert!(
                wakes.load(Ordering::SeqCst) > 0,
                "preference publication must request a frame before the harness supplies one"
            );
            owner
                .frame_dispatcher(effects.address)
                .expect("live recipient")
                .deliver(crate::VSYNC, effects)
                .expect("preference recovery frame");
            assert_eq!(
                observed.borrow().last(),
                Some(&TextSizing::linear(2.0).expect("valid scale")),
                "a failing sibling must not discard accepted preferences"
            );
        }
        owner
            .update_preferences(
                flui_platform::SystemPreferences::default()
                    .with_text_scale(1.0)
                    .expect("valid preference"),
                &recipients[0].0,
            )
            .expect("next preference update");
        for (effects, observed, _) in &recipients {
            owner
                .frame_dispatcher(effects.address)
                .expect("live recipient")
                .deliver(crate::VSYNC, effects)
                .expect("next frame after recovery");
            assert_eq!(
                observed.borrow().last(),
                Some(&TextSizing::linear(1.0).expect("valid scale"))
            );
        }
        owner.shutdown(&recipients[0].0);
    }
}

fn preference_fanout_passes_a_closed_sibling() {
    let owner = OwnerHost::new();
    let (closing, _) = preference_recipient(&owner);
    let (open, observed) = preference_recipient(&owner);
    owner
        .presentation_dispatcher(closing.address)
        .expect("closing window")
        .close(&closing)
        .expect("close the first recipient");
    owner
        .update_preferences(text_scale(2.0), &open)
        .expect("deliver past a closed sibling");
    owner
        .frame_dispatcher(open.address)
        .expect("live recipient")
        .deliver(crate::VSYNC, &open)
        .expect("frame after the update");
    assert_eq!(
        observed.borrow().last(),
        Some(&TextSizing::linear(2.0).expect("valid scale")),
        "a closed sibling cost the remaining recipient its delivery"
    );
    assert!(
        owner.frame_dispatcher(closing.address).is_err(),
        "the closed recipient stays retired"
    );
    owner.shutdown(&open);
}

/// The host commits a revision before any of its delivery runs: the owner turn
/// that delivers it already finds it accepted.
fn a_revision_is_accepted_before_the_turn_that_delivers_it() {
    let owner = OwnerHost::new();
    let (recipient, _) = preference_recipient(&owner);
    recipient.accepted_at_turn_end.borrow_mut().clear();
    assert!(matches!(
        owner
            .update_preferences(text_scale(2.0), &recipient)
            .expect("deliver"),
        flui_runtime::owner::Delivery::Driven
    ));
    assert_eq!(
        *recipient.accepted_at_turn_end.borrow(),
        [true],
        "the turn that delivered the revision ran before the host accepted it"
    );
    owner.shutdown(&recipient);
}

fn an_older_preference_revision_cannot_replace_a_newer_seed() {
    let owner = OwnerHost::new();
    let (first, _) = preference_recipient(&owner);
    let prepared = Rc::new(RefCell::new(Some(
        owner.prepare_runtime(crate::owner_publication::runtime()),
    )));
    let refused = Rc::new(Cell::new(false));
    let first = Rc::new(first);
    {
        let (owner, prepared, refused, effects) = (
            owner.clone(),
            Rc::clone(&prepared),
            Rc::clone(&refused),
            Rc::clone(&first),
        );
        // While the first runtime's callback runs, two revisions are accepted
        // and their deliveries queue behind it. A runtime published now would
        // queue its initialization behind the older revision; the owner
        // refuses the publication instead, so no seed can be overtaken.
        first
            .owner
            .presentation_dispatcher(first.address)
            .expect("first window")
            .test_callback(
                Box::new(move |_| {
                    owner
                        .update_preferences(text_scale(2.0), &*effects)
                        .expect("first revision");
                    owner
                        .update_preferences(text_scale(3.0), &*effects)
                        .expect("second revision");
                    let install = prepared.borrow_mut().take().expect("prepared once");
                    match owner.publication(install) {
                        Ok(_) => panic!("a runtime was published behind queued revisions"),
                        Err(refusal) => {
                            refused.set(matches!(
                                refusal.error,
                                flui_runtime::owner::PublicationError::Busy
                            ));
                            *prepared.borrow_mut() = Some(refusal.prepared);
                        }
                    }
                }),
                &*first,
            )
            .expect("run the first runtime's callback");
    }
    assert!(refused.get(), "the owner refused the publication as busy");
    // A runtime the host builds after the callback starts from the newest
    // accepted revision, as the composition root seeds every runtime.
    let mut late = seeded_runtime(&owner);
    let observed: Rc<RefCell<Vec<TextSizing>>> = Rc::default();
    late.attach_root_widget(&PreferenceReader(Rc::clone(&observed)))
        .expect("mount the late consumer");
    pump_once(&mut late);
    assert_eq!(
        *observed.borrow(),
        [TextSizing::linear(3.0).expect("valid scale")],
        "the late runtime's first build must read the newest accepted revision"
    );
    owner.shutdown(&*first);
}

/// Preferences and input accepted while the owner is busy run in the order they
/// were accepted, and no frame separates them: each wheel input scrolls by the
/// step of the revision accepted just before it, not of an earlier or later one.
fn queued_preferences_are_not_coalesced_across_an_input() {
    use flui_platform::input::pointer::{
        PointerEvent, PointerId, PointerKind, PointerPosition, PointerSource, ScrollDelta,
        ScrollEvent, ScrollUnit,
    };
    use flui_platform::{EventTime, PlatformInput, SystemPreferences, WheelPreferences, WheelStep};
    use flui_runtime::owner::{Delivery, InputOutcome};

    let owner = OwnerHost::new();
    let runtime = crate::owner_publication::runtime();
    let scroll = flui_widgets::ScrollController::new();
    runtime
        .attach_root_widget(&NestedWheelScroll {
            authored_gestures: false,
            child: flui_widgets::SingleChildScrollView::new()
                .controller(scroll.clone())
                .child(flui_widgets::SizedBox::new(800.0, 5000.0)),
        })
        .expect("mount scroll consumer");
    let address = owner
        .publication(owner.prepare_runtime(runtime))
        .expect("publish")
        .commit();
    let effects = Rc::new(Effects::new(address, &owner));
    owner
        .frame_dispatcher(address)
        .expect("frame")
        .deliver(crate::VSYNC, &*effects)
        .expect("mount frame");
    let lines = |count| {
        SystemPreferences::default()
            .with_wheel(WheelPreferences::default().with_vertical(WheelStep::Lines(count)))
    };
    let detents = |count: f64| {
        PlatformInput::Pointer(PointerEvent::Scroll(ScrollEvent::new(
            PointerSource::new(
                PointerId::try_from(1_u64).expect("pointer"),
                PointerKind::Mouse,
            ),
            EventTime::from_nanos(1),
            PointerPosition::try_new(flui_foundation::geometry::Point::new(100.0, 100.0))
                .expect("point"),
            ScrollDelta::try_new(ScrollUnit::Detents, 0.0, count).expect("distance"),
        )))
    };
    let input = owner.presentation_dispatcher(address).expect("input");
    let (host, target, native) = (owner.clone(), input.clone(), Rc::clone(&effects));
    // Everything the callback accepts joins the queue behind it, so nothing is
    // delivered until all four are accepted: the only way to coalesce them is
    // to merge or drop one.
    input
        .test_callback(
            Box::new(move |_| {
                assert_eq!(
                    host.update_preferences(lines(2), &*native),
                    Ok(Delivery::Queued)
                );
                assert_eq!(
                    target.input(detents(1.0), &*native),
                    Ok(InputOutcome::Queued)
                );
                assert_eq!(
                    host.update_preferences(lines(3), &*native),
                    Ok(Delivery::Queued)
                );
                assert_eq!(
                    target.input(detents(2.0), &*native),
                    Ok(InputOutcome::Queued)
                );
            }),
            &*effects,
        )
        .expect("run the callback");
    // One line is 53 logical pixels, and a wheel the host has said nothing about
    // scrolls one line. The first input moves 1 detent and the second 2, so the
    // two-line then three-line revisions give 2 + 2 * 3 = 8 lines; no other
    // pairing of {none, two, three} lines over the two inputs sums to 8.
    assert_eq!(
        scroll.pixels(),
        8.0 * 53.0,
        "each input must observe the revision accepted just before it"
    );
    owner.shutdown(&*effects);
}

/// A runtime seeded with the host's latest accepted preferences, before any
/// root is mounted: the order the composition root builds every runtime in.
fn seeded_runtime(owner: &OwnerHost) -> UiRuntime {
    use flui_runtime::ui_runtime::RuntimeHostServices;
    use std::sync::{Arc, atomic::AtomicBool};

    UiRuntime::try_new(
        crate::owner_publication::window(),
        1.0,
        RuntimeHostServices::new(
            Arc::new(|| {}),
            Arc::new(AtomicBool::new(false)),
            &flui_painting::FontCollection::new(),
            flui_scheduler::ClockSource::Platform,
        )
        .with_preferences(
            owner
                .preferences()
                .expect("live owner")
                .expect("accepted preferences"),
        ),
    )
    .expect("seeded runtime")
}

/// One frame of a runtime that is not published to an owner.
fn pump_once(runtime: &mut UiRuntime) {
    let mut sink = Sink {
        size: Rc::new(Cell::new((800, 600))),
        submitted: 0,
        paragraphs: Vec::new(),
    };
    let _ = runtime.pump(
        &mut flui_runtime::pump::SampledClock(web_time::Instant::now()),
        &mut sink,
    );
}

fn text_scale_reaches_a_late_runtime_and_its_later_presentation() {
    let owner = OwnerHost::new();
    let (first, _) = preference_recipient(&owner);
    owner
        .update_preferences(text_scale(2.0), &first)
        .expect("scale before the late runtime exists");
    let mut late = seeded_runtime(&owner);
    let observed: Rc<RefCell<Vec<TextSizing>>> = Rc::default();
    late.attach_root_widget(&PreferenceReader(Rc::clone(&observed)))
        .expect("late root");
    pump_once(&mut late);
    let second = late.install_presentation(
        late.assemble_presentation(crate::owner_publication::window())
            .expect("the presentation is assembled"),
    );
    late.attach_root_widget_to(second, &PreferenceReader(Rc::clone(&observed)))
        .expect("later presentation root");
    pump_once(&mut late);
    let scaled = TextSizing::linear(2.0).expect("valid scale");
    assert_eq!(
        *observed.borrow(),
        [scaled.clone(), scaled],
        "a late runtime and its later presentation must start from the accepted scale"
    );
    owner.shutdown(&first);
}

fn queued_state_bursts_coalesce_between_observing_frames() {
    let owner = OwnerHost::new();
    let runtime = crate::owner_publication::runtime();
    let observed = Rc::default();
    let brightness = Rc::default();
    let text_scale = Rc::default();
    runtime
        .attach_root_widget(&MetricsReader {
            observed: Rc::clone(&observed),
            owner: owner.clone(),
            contrast: Rc::default(),
            brightness: Rc::clone(&brightness),
            text_scale: Rc::clone(&text_scale),
            padding: Rc::default(),
        })
        .expect("mount state consumer");
    let address = owner
        .publication(owner.prepare_runtime(runtime))
        .expect("publish")
        .commit();
    let size = Rc::new(Cell::new((800, 600)));
    let effects = Effects {
        address,
        sink: RefCell::new(Sink {
            size: Rc::clone(&size),
            submitted: 0,
            paragraphs: Vec::new(),
        }),
        size,
        frame_time: Cell::new(web_time::Instant::now()),
        trace: RefCell::new(Vec::new()),
        expects_present: Cell::new(Some(true)),
        owner: owner.clone(),
        burst: Cell::new(true),
        native_sizes: RefCell::new(Vec::new()),
        fail_resize: Cell::new(false),
        fail_tail: Cell::new(false),
        geometry_gate: RefCell::new(None),
        accepted_at_turn_end: RefCell::default(),
    };
    owner
        .frame_dispatcher(address)
        .expect("frame")
        .deliver(crate::VSYNC, &effects)
        .expect("deliver burst and frames");
    assert_eq!(
        *effects.native_sizes.borrow(),
        [
            (Size::new(200.0, 100.0), 2.0),
            (Size::new(400.0, 100.0), 2.0)
        ],
        "only latest metrics in each pending segment reach native resize"
    );
    assert_eq!(
        &observed.borrow()[1..],
        [
            (Size::new(200.0, 100.0), 2.0),
            (Size::new(400.0, 100.0), 2.0)
        ]
    );
    assert_eq!(
        &brightness.borrow()[1..],
        [
            flui_platform::Brightness::Dark,
            flui_platform::Brightness::Light
        ]
    );
    assert_eq!(
        &text_scale.borrow()[1..],
        [
            TextSizing::linear(2.0).expect("valid scale"),
            TextSizing::linear(1.0).expect("valid scale")
        ],
        "each frame observes its admitted preference snapshot, even when the host has already accepted a newer one"
    );
    owner.shutdown(&effects);
}

fn resize_failure_preserves_other_batched_window_state() {
    use flui_platform::Brightness;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };

    for (resize_fails, wake_fails, tail_fails) in [
        (false, false, false),
        (true, false, false),
        (false, true, false),
        (false, false, true),
        (true, true, false),
        (true, false, true),
        (false, true, true),
        (true, true, true),
    ] {
        let owner = OwnerHost::new();
        let fail_wake = Arc::new(AtomicBool::new(false));
        let failed_wakes = Arc::new(AtomicUsize::new(0));
        let (gate, attempts) = (Arc::clone(&fail_wake), Arc::clone(&failed_wakes));
        let runtime = crate::owner_publication::runtime_with_wake(Arc::new(move || {
            if gate.load(Ordering::Acquire) {
                attempts.fetch_add(1, Ordering::SeqCst);
                panic!("window wake failure");
            }
        }));
        let observed = Rc::default();
        let brightness = Rc::default();
        let padding = Rc::default();
        let text_scale = Rc::default();
        runtime
            .attach_root_widget(&MetricsReader {
                observed: Rc::clone(&observed),
                owner: owner.clone(),
                contrast: Rc::default(),
                brightness: Rc::clone(&brightness),
                text_scale: Rc::clone(&text_scale),
                padding: Rc::clone(&padding),
            })
            .expect("mount actual window-state consumer");
        let address = owner
            .publication(owner.prepare_runtime(runtime))
            .expect("publish")
            .commit();
        let size = Rc::new(Cell::new((800, 600)));
        let effects = Effects {
            address,
            sink: RefCell::new(Sink {
                size: Rc::clone(&size),
                submitted: 0,
                paragraphs: Vec::new(),
            }),
            size,
            frame_time: Cell::new(web_time::Instant::now()),
            trace: RefCell::new(Vec::new()),
            expects_present: Cell::new(Some(true)),
            owner: owner.clone(),
            burst: Cell::new(false),
            native_sizes: RefCell::new(Vec::new()),
            fail_resize: Cell::new(false),
            fail_tail: Cell::new(false),
            geometry_gate: RefCell::new(None),
            accepted_at_turn_end: RefCell::default(),
        };
        let frame = owner.frame_dispatcher(address).expect("frame");
        let target = owner.presentation_dispatcher(address).expect("window");
        frame
            .deliver(crate::VSYNC, &effects)
            .expect("initial scene");
        effects.expects_present.set(Some(false));
        {
            let _callback = owner.begin_callback(&effects).expect("physical callback");
            for _ in 0..32 {
                frame
                    .deliver(crate::VSYNC, &effects)
                    .expect("spend callback budget");
            }
            for observation in [
                WindowObservation::Brightness(Brightness::Light),
                WindowObservation::Insets(
                    flui_platform::WindowInsets::ZERO
                        .try_with_safe_area(EdgeInsets::all(3.0))
                        .expect("a finite safe area"),
                ),
                WindowObservation::Metrics(crate::window_metrics(100.0, 100.0, 1.5)),
                WindowObservation::Brightness(Brightness::Dark),
                WindowObservation::Insets(
                    flui_platform::WindowInsets::ZERO
                        .try_with_safe_area(EdgeInsets::all(12.0))
                        .expect("a finite safe area"),
                ),
                WindowObservation::Metrics(crate::window_metrics(200.0, 100.0, 2.0)),
            ] {
                target
                    .observe(observation, &effects)
                    .expect("admit pending state");
            }
            owner
                .update_preferences(
                    flui_platform::SystemPreferences::default()
                        .with_text_scale(2.0)
                        .expect("valid preference"),
                    &effects,
                )
                .expect("admit preferences after window state");
        }
        effects.fail_resize.set(resize_fails);
        effects.fail_tail.set(tail_fails);
        fail_wake.store(wake_fails, Ordering::Release);
        let result = catch_unwind(AssertUnwindSafe(|| owner.continue_work(&effects)));
        fail_wake.store(false, Ordering::Release);
        assert_eq!(
            failed_wakes.load(Ordering::SeqCst) != 0,
            wake_fails,
            "the failing wake path was reached"
        );
        // The resize and the wake fail inside the window-state operation and
        // are contained (ADR-0258 §1); the completion hook failing leaves.
        if tail_fails {
            let failure = result.expect_err("the completion hook's failure leaves the turn");
            assert_eq!(
                failure.downcast_ref::<&str>(),
                Some(&"owner completion failure")
            );
        } else {
            result.expect("the window-state operation's failures are contained");
        }
        frame
            .surface_restored(&effects)
            .expect("next native opportunity");
        effects.expects_present.set(Some(true));
        frame
            .deliver(crate::VSYNC, &effects)
            .expect("recovery scene");
        assert_eq!(
            text_scale.borrow().last(),
            Some(&TextSizing::linear(2.0).expect("valid scale")),
            "accepted preferences remain deliverable after preceding window-state and completion failures"
        );
        assert_eq!(
            brightness.borrow().last(),
            Some(&Brightness::Dark),
            "accepted appearance survives native failure; resize={resize_fails}, tail={tail_fails}"
        );
        assert_eq!(
            padding.borrow().last(),
            Some(&EdgeInsets::all(12.0)),
            "accepted safe area survives native failure"
        );
        let metrics = if resize_fails {
            (Size::new(800.0, 600.0), 1.0)
        } else {
            (Size::new(200.0, 100.0), 2.0)
        };
        assert_eq!(
            observed.borrow().last(),
            Some(&metrics),
            "logical geometry is not published when native resize failed"
        );
        target
            .observe(
                WindowObservation::Metrics(crate::window_metrics(300.0, 100.0, 1.5)),
                &effects,
            )
            .expect("a later resize still works");
        frame
            .deliver(crate::VSYNC, &effects)
            .expect("scene after subsequent resize");
        assert_eq!(
            observed.borrow().last(),
            Some(&(Size::new(300.0, 100.0), 1.5))
        );
        owner.shutdown(&effects);
    }
}

fn pointer_stream_and_keyboard_survive_interleaved_resize() {
    use flui_foundation::geometry::Offset;
    use flui_interaction::{
        events::{Code, PointerKind},
        testing::input::{KeyEventBuilder, pointer_cancel, pointer_down, pointer_move, pointer_up},
    };
    use flui_platform::{PlatformInput, WindowExecutionState};
    use flui_runtime::owner::InputOutcome;
    use flui_widgets::{Listener, SizedBox, prelude::HitTestBehavior};

    for (pointer_type, resampling) in [
        (PointerKind::Mouse, false),
        (PointerKind::Touch, false),
        (PointerKind::Mouse, true),
        (PointerKind::Touch, true),
    ] {
        for (move_fails, key_fails) in [(false, false), (true, false), (false, true), (true, true)]
        {
            let owner = OwnerHost::new();
            let runtime = crate::owner_publication::runtime();
            runtime
                .gestures()
                .set_resampling_enabled(resampling)
                .expect("configure before contact");
            let events = Rc::new(RefCell::new(Vec::new()));
            let fail_motion_once = Cell::new(move_fails);
            let (down, movement, up, cancel, keyboard) = (
                Rc::clone(&events),
                Rc::clone(&events),
                Rc::clone(&events),
                Rc::clone(&events),
                Rc::clone(&events),
            );
            runtime
                .attach_root_widget(
                    &Listener::new()
                        .behavior(HitTestBehavior::Opaque)
                        .on_pointer_down(move |_, _| down.borrow_mut().push("down"))
                        .on_pointer_move(move |_, _| {
                            movement.borrow_mut().push("move");
                            assert!(!fail_motion_once.replace(false), "motion failure");
                        })
                        .on_pointer_up(move |_, _| up.borrow_mut().push("up"))
                        .on_pointer_cancel(move |_, _| cancel.borrow_mut().push("cancel"))
                        .child(SizedBox::new(800.0, 600.0)),
                )
                .expect("mount input consumer");
            runtime.synchronize_window_snapshot(
                runtime.presentation_id(),
                WindowExecutionState::Running,
                true,
                true,
            );
            runtime.update_host_lifecycle(flui_scheduler::AppLifecycleState::Resumed);
            runtime
                .focus_manager()
                .add_global_key_handler(Rc::new(move |_| {
                    keyboard.borrow_mut().push("key");
                    assert!(!key_fails, "keyboard failure");
                    flui_interaction::focus::KeyEventResult::Handled
                }));
            let address = owner
                .publication(owner.prepare_runtime(runtime))
                .expect("publish")
                .commit();
            let size = Rc::new(Cell::new((800, 600)));
            let effects = Effects {
                address,
                sink: RefCell::new(Sink {
                    size: Rc::clone(&size),
                    submitted: 0,
                    paragraphs: Vec::new(),
                }),
                size,
                frame_time: Cell::new(web_time::Instant::now()),
                trace: RefCell::new(Vec::new()),
                expects_present: Cell::new(Some(true)),
                owner: owner.clone(),
                burst: Cell::new(false),
                native_sizes: RefCell::new(Vec::new()),
                fail_resize: Cell::new(false),
                fail_tail: Cell::new(false),
                geometry_gate: RefCell::new(None),
                accepted_at_turn_end: RefCell::default(),
            };
            let frame = owner.frame_dispatcher(address).expect("frame");
            frame
                .deliver(crate::VSYNC, &effects)
                .expect("layout and present hit-test tree");
            let target = owner.presentation_dispatcher(address).expect("input");
            let inputs = [
                PlatformInput::Pointer(
                    pointer_down(Offset::new(10.0, 10.0), pointer_type)
                        .expect("finite pointer position"),
                ),
                PlatformInput::Pointer(
                    pointer_move(Offset::new(20.0, 10.0), pointer_type)
                        .expect("finite pointer position"),
                ),
                PlatformInput::Pointer(
                    pointer_move(Offset::new(30.0, 10.0), pointer_type)
                        .expect("finite pointer position"),
                ),
                PlatformInput::Keyboard(KeyEventBuilder::new(Code::F4).build()),
                PlatformInput::Pointer(
                    pointer_move(Offset::new(40.0, 10.0), pointer_type)
                        .expect("finite pointer position"),
                ),
                PlatformInput::Pointer(
                    pointer_up(Offset::new(30.0, 10.0), pointer_type)
                        .expect("finite pointer position"),
                ),
                PlatformInput::Pointer(
                    pointer_down(Offset::new(10.0, 10.0), pointer_type)
                        .expect("finite pointer position"),
                ),
                PlatformInput::Pointer(pointer_cancel(pointer_type)),
            ];
            effects.expects_present.set(Some(false));
            {
                let _callback = owner.begin_callback(&effects).expect("physical callback");
                for _ in 0..32 {
                    frame
                        .deliver(crate::VSYNC, &effects)
                        .expect("use physical budget");
                }
                for (index, input) in inputs.into_iter().enumerate() {
                    for width in [800.0 + index as f64, 900.0 + index as f64] {
                        target
                            .observe(
                                WindowObservation::Metrics(crate::window_metrics(
                                    width, 600.0, 1.0,
                                )),
                                &effects,
                            )
                            .expect("pending resize");
                    }
                    assert_eq!(target.input(input, &effects), Ok(InputOutcome::Queued));
                }
                assert!(
                    events.borrow().is_empty(),
                    "input must wait for the owner turn"
                );
            }
            // An input callback's failure is its operation's, contained
            // (ADR-0258 §1); the input behind it is delivered in the same turn.
            owner.continue_work(&effects);
            if move_fails {
                assert!(
                    events.borrow().contains(&"key"),
                    "accepted keyboard input survives a prior motion callback failure"
                );
            }
            let expected: &[&str] = if resampling {
                &[
                    "down", "move", "move", "key", "move", "up", "down", "cancel",
                ]
            } else {
                &["down", "move", "key", "move", "up", "down", "cancel"]
            };
            assert_eq!(
                *events.borrow(),
                expected,
                "{pointer_type:?}, resampling={resampling}"
            );
            assert_eq!(
                *effects.native_sizes.borrow(),
                (0..8)
                    .map(|index| (Size::new(900.0 + f64::from(index), 600.0), 1.0))
                    .collect::<Vec<_>>()
            );
            owner.shutdown(&effects);
        }
    }
}

/// A loader's answer that calls no code current and holds no adopter: every element a tree
/// mounts while its owner keeps this image is behind.
#[cfg(feature = "hot-reload")]
struct NothingCurrent;

#[cfg(feature = "hot-reload")]
impl flui_view::dev_reload::ImageCode for NothingCurrent {
    fn is_current(&self, _code: flui_view::dev_reload::CodeAddress) -> bool {
        false
    }

    fn adopter(&self, _view: &'static str) -> Option<flui_view::dev_reload::Adopter> {
        None
    }
}

#[cfg(feature = "hot-reload")]
#[derive(Clone, StatelessView)]
struct LateRoot;

#[cfg(feature = "hot-reload")]
impl StatelessView for LateRoot {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        flui_widgets::SizedBox::square(20.0)
    }
}

/// A presentation installed after a reassemble keeps the image the others keep, so an element
/// it mounts behind is found as theirs are (ADR-0394 §2).
#[cfg(feature = "hot-reload")]
#[test]
fn a_presentation_installed_after_a_reassemble_keeps_its_image() {
    use flui_runtime::ui_runtime::RuntimeHostServices;
    use std::sync::{Arc, atomic::AtomicBool};

    let mut runtime = UiRuntime::try_new(
        crate::owner_publication::window(),
        1.0,
        RuntimeHostServices::new(
            Arc::new(|| {}),
            Arc::new(AtomicBool::new(false)),
            &flui_painting::FontCollection::new(),
            flui_scheduler::ClockSource::Platform,
        ),
    )
    .expect("runtime");
    runtime
        .attach_root_widget(&flui_widgets::SizedBox::square(10.0))
        .expect("first root");
    pump_once(&mut runtime);
    runtime.enter(|runtime| {
        let mut first = flui_foundation::panic::FirstPanic::new();
        let _ = runtime.perform_reassemble_entered(
            flui_view::dev_reload::ReassembleImage::Lent(Rc::new(NothingCurrent)),
            &mut first,
        );
        first.resume();
    });
    pump_once(&mut runtime);
    let _ = runtime.enter(UiRuntime::take_adoptions_entered);

    let second = runtime.install_presentation(
        runtime
            .assemble_presentation(crate::owner_publication::window())
            .expect("the presentation is assembled"),
    );
    runtime
        .attach_root_widget_to(second, &LateRoot)
        .expect("later presentation root");
    pump_once(&mut runtime);

    let found = runtime.enter(UiRuntime::take_adoptions_entered);
    assert!(
        found.behind().contains(&std::any::type_name::<LateRoot>()),
        "the later presentation's root is found behind: {:?}",
        found.behind()
    );
}

/// An image whose code panics the first time a presentation asks it, and answers as
/// `NothingCurrent` after.
#[cfg(feature = "hot-reload")]
#[derive(Default)]
struct PanicsOnce(Cell<bool>);

#[cfg(feature = "hot-reload")]
impl flui_view::dev_reload::ImageCode for PanicsOnce {
    fn is_current(&self, _code: flui_view::dev_reload::CodeAddress) -> bool {
        assert!(self.0.replace(true), "the image's code panicked");
        false
    }

    fn adopter(&self, _view: &'static str) -> Option<flui_view::dev_reload::Adopter> {
        None
    }
}

/// A runtime whose host wake panics while `wakes_panic` is set, counting the wakes that did.
#[cfg(feature = "hot-reload")]
fn runtime_whose_wake_panics(
    wakes_panic: &std::sync::Arc<std::sync::atomic::AtomicBool>,
    panicked_wakes: &std::sync::Arc<std::sync::atomic::AtomicUsize>,
) -> UiRuntime {
    use flui_runtime::ui_runtime::RuntimeHostServices;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    let wakes_panic = Arc::clone(wakes_panic);
    let panicked_wakes = Arc::clone(panicked_wakes);
    UiRuntime::try_new(
        crate::owner_publication::window(),
        1.0,
        RuntimeHostServices::new(
            Arc::new(move || {
                if wakes_panic.load(Ordering::Relaxed) {
                    panicked_wakes.fetch_add(1, Ordering::Relaxed);
                    panic!("the host's wake panicked");
                }
            }),
            Arc::new(AtomicBool::new(false)),
            &flui_painting::FontCollection::new(),
            flui_scheduler::ClockSource::Platform,
        ),
    )
    .expect("runtime")
}

/// The panic `first` holds, as the message it was raised with.
#[cfg(feature = "hot-reload")]
fn held_message(first: &flui_foundation::panic::FirstPanic) -> Option<&'static str> {
    first
        .held()
        .and_then(|payload| payload.downcast_ref::<&'static str>())
        .copied()
}

/// A presentation whose reassemble panics does not stop the others: each later one still adopts
/// and reports what is behind, and the first panic is held for the caller to raise once it has
/// recorded the reassemble (ADR-0394 §2, ADR-0281).
#[cfg(feature = "hot-reload")]
#[test]
fn a_panicking_presentation_leaves_the_others_reassembled() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize},
    };

    let mut runtime = runtime_whose_wake_panics(
        &Arc::new(AtomicBool::new(false)),
        &Arc::new(AtomicUsize::new(0)),
    );
    runtime
        .attach_root_widget(&flui_widgets::SizedBox::square(10.0))
        .expect("first root");
    let second = runtime.install_presentation(
        runtime
            .assemble_presentation(crate::owner_publication::window())
            .expect("the presentation is assembled"),
    );
    runtime
        .attach_root_widget_to(second, &LateRoot)
        .expect("second root");
    pump_once(&mut runtime);

    let mut first = flui_foundation::panic::FirstPanic::new();
    let reassembled = runtime.enter(|runtime| {
        runtime.perform_reassemble_entered(
            flui_view::dev_reload::ReassembleImage::Lent(Rc::new(PanicsOnce::default())),
            &mut first,
        )
    });
    assert_eq!(
        held_message(&first),
        Some("the image's code panicked"),
        "the first presentation's panic is held for the caller"
    );
    let behind = reassembled.expect("two presentations are mounted");
    assert!(
        behind.behind().contains(&std::any::type_name::<LateRoot>()),
        "the second presentation reassembled after the first panicked: {:?}",
        behind.behind()
    );
}

/// The redraw a reassemble requests wakes the host after a presentation's reassemble panicked: a
/// panic of that wake is held behind the first, and neither leaves before the caller has
/// recorded the reassemble (ADR-0281).
#[cfg(feature = "hot-reload")]
#[test]
fn a_panicking_redraw_wake_keeps_the_reassemble_panic_first() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };

    let wakes_panic = Arc::new(AtomicBool::new(false));
    let panicked_wakes = Arc::new(AtomicUsize::new(0));
    let mut runtime = runtime_whose_wake_panics(&wakes_panic, &panicked_wakes);
    runtime
        .attach_root_widget(&flui_widgets::SizedBox::square(10.0))
        .expect("root");
    pump_once(&mut runtime);

    wakes_panic.store(true, Ordering::Relaxed);
    let mut first = flui_foundation::panic::FirstPanic::new();
    let reassembled = runtime.enter(|runtime| {
        runtime.perform_reassemble_entered(
            flui_view::dev_reload::ReassembleImage::Lent(Rc::new(PanicsOnce::default())),
            &mut first,
        )
    });
    wakes_panic.store(false, Ordering::Relaxed);
    assert!(reassembled.is_some(), "a presentation is mounted");
    assert_eq!(
        held_message(&first),
        Some("the image's code panicked"),
        "the image's panic stays first"
    );
    assert!(
        panicked_wakes.load(Ordering::Relaxed) > 0,
        "the redraw woke the host, which panicked"
    );
}
