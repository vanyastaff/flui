use std::sync::atomic::{AtomicBool as StdAtomicBool, AtomicUsize};

use super::*;

/// Minimal leaf view/element so a headless `attach_root_widget` has
/// something to mount without pulling in a widget crate.
#[derive(Clone)]
struct LeafView;

impl flui_view::RenderView for LeafView {
    type Protocol = flui_rendering::protocol::BoxProtocol;
    type RenderObject = flui_objects::RenderSizedBox;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        flui_objects::RenderSizedBox::shrink()
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        render_object.set_size(Some(0.0), Some(0.0))
    }
}

impl flui_view::View for LeafView {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}

fn test_constraints() -> BoxConstraints {
    BoxConstraints::tight(flui_foundation::geometry::Size::new(800.0, 600.0))
}

/// E2/E3 regression: `UiRuntime` hands its shared `PipelineOwner` to the
/// `WidgetsBinding` it owns, so `attach_root_widget` actually
/// bootstraps the root render tree.
#[test]
fn attach_root_widget_bootstraps_shared_render_tree() {
    let ui_runtime = UiRuntime::for_test();
    ui_runtime
        .enter(|ui_runtime| ui_runtime.attach_root_widget(&LeafView))
        .expect("attach succeeds");
    assert!(
        ui_runtime
            .probe()
            .pipeline()
            .with(|owner| owner.root_id().is_some()),
        "UiRuntime must pass its PipelineOwner to the widgets binding so the \
         root render tree bootstraps; without it the window renders nothing",
    );
    assert!(
        ui_runtime
            .renderer()
            .root_pipeline_owner()
            .with(|owner| owner.root_id().is_some()),
        "the ui_runtime's renderer exposes the same bootstrapped pipeline",
    );
}

/// The production frame path polls the async driver **exactly once**,
/// on the UI runtime's own scheduler, in the mid-frame slot — and the
/// pipeline runs afterwards, in the persistent slot.
#[test]
fn the_production_frame_polls_the_ui_runtimes_async_driver_once_before_the_pipeline() {
    let ui_runtime = UiRuntime::for_test();

    let polls = Arc::new(AtomicUsize::new(0));
    let polls_for_task = Arc::clone(&polls);
    let _token = ui_runtime
        .owner_frame()
        .async_driver()
        .spawn_local(Box::pin(async move {
            polls_for_task.fetch_add(1, Ordering::Release);
        }));
    assert_eq!(
        polls.load(Ordering::Acquire),
        0,
        "spawn must not poll inline"
    );

    let polled_before_pipeline = Arc::new(StdAtomicBool::new(false));
    let flag = Arc::clone(&polled_before_pipeline);
    let polls_probe = Arc::clone(&polls);

    ui_runtime
        .owner_frame()
        .drive_frame(
            flui_scheduler::Instant::now(),
            || {},
            || {
                flag.store(polls_probe.load(Ordering::Acquire) == 1, Ordering::Release);
                let _ = ui_runtime.draw_frame(test_constraints());
            },
        )
        .expect("runtime frame");

    assert!(
        polled_before_pipeline.load(Ordering::Acquire),
        "the async driver must be polled before the pipeline runs"
    );
    assert_eq!(
        polls.load(Ordering::Acquire),
        1,
        "exactly one driver poll per frame"
    );
}

// ---- Input lifecycle gate --------------------------------------------

// ---- Gesture-arena / pointer dispatch --------------------------------

// ---- AnimationRegistry wiring (production frame continuation) -------------------

/// A frame timestamp earlier than the previous pump (or earlier than the UI
/// runtime's own start) holds the presentation's animation time: the running
/// controller keeps its value and keeps running, and the next valid frame
/// continues from where the timeline stood.
#[test]
fn a_backwards_frame_time_holds_the_animation() {
    use crate::pump::SampledClock;
    use flui_animation::{Animation as _, AnimationController};
    use flui_foundation::{ManualClock, MonotonicClock as _};
    use std::time::Duration;

    let clock = ManualClock::new();
    let before_start = clock.now();
    clock.advance(Duration::from_secs(1));
    let mut ui_runtime = UiRuntime::for_test_on_manual_clock(&clock);
    ui_runtime
        .enter(|ui_runtime| ui_runtime.attach_root_widget(&LeafView))
        .expect("attach succeeds");
    let start = ui_runtime.start;
    let mut sink = ScriptedSink::always_presents();
    let owner = AnimationController::builder(Duration::from_secs(1))
        .build_on(Some(&ui_runtime.animation_registry()));
    let controller = owner.controller();
    controller.forward().expect("fresh controller forwards");

    // The first tick anchors the run; 250 ms later it is a quarter through.
    let _ = ui_runtime.pump(
        &mut SampledClock(start + Duration::from_millis(500)),
        &mut sink,
    );
    let _ = ui_runtime.pump(
        &mut SampledClock(start + Duration::from_millis(750)),
        &mut sink,
    );
    let held = controller.value();
    assert!((held - 0.25).abs() < 1e-9, "a quarter through, got {held}");

    for (case, at) in [
        ("before_start", before_start),
        ("backwards", start + Duration::from_millis(600)),
    ] {
        let _ = ui_runtime.pump(&mut SampledClock(at), &mut sink);
        assert_eq!(
            controller.value().to_bits(),
            held.to_bits(),
            "{case}: the value holds"
        );
        assert!(controller.is_animating(), "{case}: the run keeps running");
        assert!(
            ui_runtime.animation_registry().has_running(),
            "{case}: the run still demands frames"
        );
    }

    let _ = ui_runtime.pump(&mut SampledClock(start + Duration::from_secs(1)), &mut sink);
    let resumed = controller.value();
    assert!(
        (resumed - 0.5).abs() < 1e-9,
        "continues from the timeline, got {resumed}"
    );
}

// ---- render_frame retry / first-frame-deferral semantics ----

fn mount_root() -> UiRuntime {
    let ui_runtime = UiRuntime::for_test();
    ui_runtime
        .enter(|ui_runtime| ui_runtime.attach_root_widget(&LeafView))
        .expect("attach succeeds");
    ui_runtime
}

#[test]
fn surface_lost_keeps_needs_redraw_armed_for_a_retry() {
    let ui_runtime = mount_root();
    let mut backend = ScriptedSink::single_shot(SubmitVerdict::SurfaceStale);

    ui_runtime.mark_rendered();
    let presented = ui_runtime.render_frame(&mut backend);

    assert!(!presented, "a SurfaceLost frame never reaches present()");
    assert_eq!(
        backend.submit_calls, 1,
        "precondition: the mounted scene actually reached render_scene"
    );
    assert!(
        ui_runtime.needs_redraw(),
        "a dropped SurfaceLost frame must re-arm needs_redraw so the next wake \
         actually retries"
    );
}

/// A leaf that names itself to assistive technology, so the root it mounts builds a
/// semantics node.
#[derive(Clone)]
struct LabelledLeafView;

impl flui_view::ConfiguredView for LabelledLeafView {
    type Protocol = flui_rendering::protocol::BoxProtocol;
    type Render = flui_objects::RenderSemanticsAnnotations;

    fn configure(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        _shown: Option<&Self::Render>,
    ) -> Self::Render {
        let mut configuration = flui_semantics::SemanticsConfiguration::new();
        configuration.set_label("Leaf");
        flui_objects::RenderSemanticsAnnotations::from_configuration(configuration)
    }
}

flui_view::impl_render_view!(LabelledLeafView);

/// A root unmounted while the semantics tree holds its nodes asks for the frame that removes
/// them, though the unmount leaves no render node dirty, and that frame empties the tree.
#[test]
fn an_unmounted_root_asks_for_the_frame_that_empties_its_semantics() {
    let ui_runtime = UiRuntime::for_test();
    ui_runtime
        .presentations
        .primary()
        .semantics_host()
        .set_platform_semantics_enabled(true);
    ui_runtime
        .enter(|ui_runtime| ui_runtime.attach_root_widget(&LabelledLeafView))
        .expect("attach succeeds");
    let mut sink = ScriptedSink::always_presents();
    ui_runtime.mark_rendered();
    assert!(
        ui_runtime.render_frame(&mut sink),
        "the first frame presents"
    );
    let nodes = || {
        ui_runtime.probe().pipeline().with(|pipeline| {
            pipeline
                .semantics_owner()
                .expect("semantics is enabled")
                .tree()
                .len()
        })
    };
    assert!(nodes() > 0, "the root built a semantics node");
    assert!(
        !ui_runtime.has_pending_work(),
        "nothing waits once the frame ran"
    );

    ui_runtime.enter(|ui_runtime| ui_runtime.widgets().detach_root_widget());
    assert!(
        ui_runtime.has_pending_work(),
        "the removed root's semantics nodes wait for a frame"
    );
    ui_runtime.render_frame(&mut sink);
    assert_eq!(nodes(), 0, "the frame removed what the root built");
    assert!(!ui_runtime.has_pending_work());
}

/// A presentation stores its ratio once (ADR-0415 §3): its pipeline cell,
/// which paint and the scroll physics read without borrowing the owner, and
/// its animation registry, which a spring on a length rests against, read one
/// store, and its media query publishes the same value to widgets. Assembly
/// sets all three, a metrics change sets all three, and a metrics change whose
/// surface resize panics sets none.
#[test]
fn the_pipeline_and_the_registry_share_the_presentation_ratio() {
    use crate::owner::WindowObservation;
    use flui_foundation::PresentationAddress;
    use flui_foundation::geometry::{DevicePixelRatio, Size, WindowMetrics};

    let ratio = |value: f64| DevicePixelRatio::try_new(value).expect("a ratio in range");
    let shared = |ui_runtime: &UiRuntime, id: PresentationId| {
        let presentation = ui_runtime.presentations.get(id).expect("installed");
        let pipeline = presentation
            .renderer()
            .root_pipeline_owner()
            .device_pixel_ratio();
        let registry = presentation.animation_registry().device_pixel_ratio();
        assert_eq!(pipeline, registry, "the pipeline and the registry agree");
        let media = ui_runtime
            .media_query_for(id)
            .expect("installed")
            .snapshot()
            .device_pixel_ratio;
        assert_eq!(
            media,
            pipeline.get(),
            "the media query publishes the same ratio"
        );
        pipeline
    };

    // Assembly with no ratio reported: all read ONE.
    let mut ui_runtime = UiRuntime::for_test();
    let primary = ui_runtime.presentation_id();
    assert_eq!(shared(&ui_runtime, primary), DevicePixelRatio::ONE);

    // Assembly of a window at 2, through the presentation factory: all read 2
    // before any metrics change.
    let window: Rc<dyn flui_platform::PlatformWindow> = Rc::new(
        flui_platform::testing::MockWindow::new()
            .with_id(flui_platform::WindowId::try_from_raw(42).expect("a nonzero window id"))
            .with_size(400.0, 300.0)
            .with_scale_factor(ratio(2.0)),
    );
    let assembled = ui_runtime
        .presentation_factory()
        .assemble(window.into())
        .unwrap_or_else(|_| panic!("a live UI runtime assembles"));
    let second = ui_runtime.install_presentation(assembled);
    assert_eq!(shared(&ui_runtime, second), ratio(2.0));

    // A metrics change to 3 reaches both.
    let address = PresentationAddress {
        ui_runtime_id: ui_runtime.id(),
        presentation_id: second,
    };
    let metrics = |scale: f64| {
        WindowMetrics::from_logical(Size::new(400.0, 300.0), ratio(scale)).expect("metrics")
    };
    ui_runtime.apply_window_observation(address, WindowObservation::Metrics(metrics(3.0)), &|_| {});
    assert_eq!(shared(&ui_runtime, second), ratio(3.0));
    assert_eq!(
        shared(&ui_runtime, primary),
        DevicePixelRatio::ONE,
        "only its own"
    );

    // A surface resize that panics leaves both at the old ratio.
    let failed = flui_foundation::panic::catch(|| {
        ui_runtime.apply_window_observation(
            address,
            WindowObservation::Metrics(metrics(1.5)),
            &|_| panic!("surface resize failure"),
        );
    });
    assert!(failed.is_err(), "the resize failure resumes");
    assert_eq!(shared(&ui_runtime, second), ratio(3.0));
}
