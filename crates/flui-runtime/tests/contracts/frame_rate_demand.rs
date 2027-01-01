//! When a presentation asks its display for the highest refresh rate, and when
//! it lets go (ADR-0236): the demand the runtime decides and the edges it
//! publishes to the host through the owner's effects.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use flui_animation::AnimationController;
use flui_foundation::geometry::Offset;
use flui_foundation::{ManualClock, MonotonicClock, PresentationAddress};
use flui_interaction::events::{PointerKind, make_down_event, make_up_event};
use flui_platform::PlatformInput;
use flui_runtime::frame_rate_demand::{FRAME_RATE_HOLD, FrameRateDemand};
use flui_runtime::owner::{OwnerHost, PresentationDispatcher, WindowObservation};
use flui_runtime::testing::{HostCall, ScriptedHost};

use crate::HostInputExt as _;
use flui_runtime::pump::SampledClock;
use flui_runtime::ui_runtime::{RuntimeHostServices, UiRuntime};

/// Every demand edge `host` was told.
fn edges(host: &ScriptedHost) -> Vec<(PresentationAddress, FrameRateDemand)> {
    let calls = host.calls();
    let edges = calls.iter().filter_map(|call| match call {
        HostCall::FrameRateDemandChanged(address, demand) => Some((*address, *demand)),
        _ => None,
    });
    edges.collect()
}

struct Rig {
    owner: OwnerHost,
    address: PresentationAddress,
    clock: ManualClock,
    host: ScriptedHost,
    window: PresentationDispatcher,
    controller: flui_animation::DrivenController,
    _native_window: Rc<dyn flui_platform::PlatformWindow>,
}

impl Rig {
    /// A mounted, resumed presentation on a clock the test advances, with one
    /// animation controller registered that has not started.
    fn new() -> Self {
        Self::hosted_by(ScriptedHost::new().tracking_frame_rate_demand())
    }

    /// The same, with its frames pumped at the clock by `host`.
    fn hosted_by(host: ScriptedHost) -> Self {
        Self::hosted_with_root(host, &flui_widgets::SizedBox::new(100.0, 100.0))
    }

    fn hosted_with_root<V: flui_view::View + Clone>(host: ScriptedHost, root: &V) -> Self {
        let clock = ManualClock::new();
        let window = crate::owner_publication::window();
        // A native host owns the window; the runtime holds it weakly.
        let native_window = Rc::clone(window.window());
        let runtime = UiRuntime::try_new(
            window,
            1.0,
            RuntimeHostServices::new(
                Arc::new(|| {}),
                Arc::new(AtomicBool::new(false)),
                &flui_painting::FontCollection::new(),
                flui_scheduler::ClockSource::Manual(clock.clone()),
            ),
        )
        .expect("manual-clock runtime");
        runtime.synchronize_window_snapshot(
            runtime.presentation_id(),
            flui_platform::WindowExecutionState::Running,
            true,
            true,
        );
        runtime.update_host_lifecycle(flui_scheduler::AppLifecycleState::Resumed);
        runtime.attach_root_widget(root).expect("root");
        let controller = AnimationController::builder(Duration::from_secs(10))
            .build_on(Some(&runtime.animation_registry()));
        let owner = OwnerHost::new();
        let address = owner
            .publication(owner.prepare_runtime(runtime))
            .expect("publish")
            .commit();
        let window = owner.presentation_dispatcher(address).expect("window");
        let rig = Self {
            owner,
            address,
            host: {
                let clock = clock.clone();
                host.on_frame(move |_, _, runtime| {
                    let _ = runtime.pump(
                        &mut SampledClock(clock.now()),
                        &mut flui_runtime::testing::ScriptedSink::always_presents()
                            .with_size(160, 80),
                    );
                })
            },
            clock,
            window,
            controller,
            _native_window: native_window,
        };
        // Let the start-up geometry query settle, so the only deadline left is
        // the one under test.
        rig.advance(Duration::from_secs(1));
        rig.frame();
        assert_eq!(
            rig.next_wake()
                .map(|at| at.saturating_duration_since(rig.clock.now())),
            None,
            "a quiet presentation has no deadline"
        );
        rig
    }

    fn frame(&self) {
        self.owner
            .frame_dispatcher(self.address)
            .expect("frame authority")
            .deliver(crate::VSYNC, &self.host)
            .expect("frame");
    }

    fn advance(&self, by: Duration) {
        self.clock.advance(by);
    }

    fn touch(&self, down: bool) {
        let at = Offset::new(10.0, 10.0);
        let event = if down {
            make_down_event(at, PointerKind::Touch)
        } else {
            make_up_event(at, PointerKind::Touch)
        }
        .expect("a finite pointer event");
        self.window
            .input(PlatformInput::Pointer(event), &self.host)
            .expect("input");
    }

    fn demands(&self) -> Vec<FrameRateDemand> {
        let edges = edges(&self.host).into_iter();
        let demands = edges.map(|(address, demand)| {
            assert_eq!(address, self.address, "the edge names its presentation");
            demand
        });
        demands.collect()
    }

    fn next_wake(&self) -> Option<web_time::Instant> {
        self.owner.next_wake().expect("owner is idle")
    }

    fn pending_work(&self) -> bool {
        let seen = Rc::new(RefCell::new(None));
        let slot = Rc::clone(&seen);
        self.window
            .test_callback(
                Box::new(move |runtime| *slot.borrow_mut() = Some(runtime.has_pending_work())),
                &self.host,
            )
            .expect("read the runtime");
        seen.take().expect("read synchronously")
    }
}

#[test]
fn animation_demand_raises_the_hint() {
    let rig = Rig::new();
    rig.frame();
    assert_eq!(rig.demands(), [], "a still screen asks for nothing");
    rig.controller.controller().forward().expect("start");
    rig.advance(Duration::from_millis(16));
    rig.frame();
    assert_eq!(rig.demands(), [FrameRateDemand::Active]);
    rig.advance(Duration::from_millis(16));
    rig.frame();
    assert_eq!(
        rig.demands(),
        [FrameRateDemand::Active],
        "a running animation publishes the edge once, not once per frame"
    );
}

#[test]
fn active_pointer_contact_raises_the_hint() {
    let rig = Rig::new();
    rig.touch(true);
    assert_eq!(
        rig.demands(),
        [FrameRateDemand::Active],
        "a finger on the screen asks before any frame is produced"
    );
    rig.advance(FRAME_RATE_HOLD * 4);
    rig.frame();
    assert_eq!(
        rig.demands(),
        [FrameRateDemand::Active],
        "a contact that is still down never lets go"
    );
}

#[test]
fn static_screen_releases_the_hint_after_the_hold_via_a_wake_deadline() {
    let rig = Rig::new();
    rig.touch(true);
    rig.advance(Duration::from_millis(40));
    rig.touch(false);
    let released_at = rig.clock.now();
    assert_eq!(
        rig.demands(),
        [FrameRateDemand::Active],
        "the hold keeps the rate through the lift"
    );
    assert_eq!(
        rig.next_wake(),
        Some(released_at + FRAME_RATE_HOLD),
        "no frame will come on a static screen, so the hold is a wake deadline"
    );
    assert!(!rig.pending_work(), "the hold is not due yet");

    rig.advance(FRAME_RATE_HOLD.saturating_sub(Duration::from_millis(1)));
    assert!(!rig.pending_work(), "one millisecond short of the hold");
    rig.advance(Duration::from_millis(1));
    assert!(
        rig.pending_work(),
        "a due hold is work, or the frame closure skips and the loop spins"
    );
    rig.frame();
    assert_eq!(
        rig.demands(),
        [FrameRateDemand::Active, FrameRateDemand::Idle]
    );
    assert_eq!(rig.next_wake(), None, "the release leaves no deadline");
    assert!(!rig.pending_work());
}

#[test]
fn no_hold_arms_without_the_host_capability() {
    let rig = Rig::hosted_by(ScriptedHost::new());
    rig.touch(true);
    rig.touch(false);
    assert_eq!(rig.demands(), [], "a host that did not ask is told nothing");
    assert_eq!(
        rig.next_wake(),
        None,
        "and no hold deadline joins the wake sources of its loop"
    );
    rig.advance(FRAME_RATE_HOLD);
    assert!(!rig.pending_work());
}

#[test]
fn a_hidden_presentation_releases_at_once_and_is_not_busy() {
    let rig = Rig::new();
    rig.touch(true);
    rig.touch(false);
    assert_eq!(rig.demands(), [FrameRateDemand::Active]);
    rig.window
        .observe(WindowObservation::Visibility(false), &rig.host)
        .expect("hide");
    assert_eq!(
        rig.demands(),
        [FrameRateDemand::Active, FrameRateDemand::Idle],
        "a hidden presentation draws nothing, so its hold is not waited out"
    );
    rig.advance(FRAME_RATE_HOLD);
    assert_eq!(rig.next_wake(), None, "no stale hold deadline is left");
    assert!(
        !rig.pending_work(),
        "no due hold without a work item to clear it"
    );
}

#[test]
fn a_demand_whose_delivery_panicked_is_delivered_by_the_next_work_item() {
    let fails = Cell::new(true);
    let rig = Rig::hosted_by(ScriptedHost::new().on_frame_rate_demand(move |_, _, _| {
        assert!(!fails.replace(false), "scripted demand hook failure");
    }));
    let failed = flui_foundation::panic::catch(|| rig.touch(true));
    assert!(failed.is_err(), "the hook's failure propagates");
    assert_eq!(
        rig.demands(),
        [FrameRateDemand::Active],
        "offered, and failed"
    );
    rig.frame();
    assert_eq!(
        rig.demands(),
        [FrameRateDemand::Active; 2],
        "the edge is owed until a delivery succeeds"
    );
    rig.frame();
    assert_eq!(rig.demands(), [FrameRateDemand::Active; 2], "and only then");
}

#[test]
fn closing_a_presentation_releases_its_delivered_demand() {
    let rig = Rig::new();
    rig.touch(true);
    assert_eq!(rig.demands(), [FrameRateDemand::Active]);
    rig.window.close(&rig.host).expect("close");
    assert_eq!(
        rig.demands(),
        [FrameRateDemand::Active, FrameRateDemand::Idle],
        "the window outlives the presentation and would keep the high rate"
    );
    let calls = rig.host.calls();
    let released = HostCall::FrameRateDemandChanged(rig.address, FrameRateDemand::Idle);
    let order = [released, HostCall::RetirePresentation(rig.address, None)]
        .map(|wanted| calls.iter().position(|call| *call == wanted));
    assert!(
        order[0].is_some() && order[0] < order[1],
        "the release reaches the host before it unfollows the window: {calls:?}"
    );
}

#[test]
fn a_panicking_work_item_keeps_the_delivered_demand_for_the_next_release() {
    let rig = Rig::new();
    rig.touch(true);
    assert_eq!(rig.demands(), [FrameRateDemand::Active]);
    // The work item's failure is contained by the owner (ADR-0258 §1).
    let _ = rig.window.test_callback(
        Box::new(|_| panic!("scripted work item failure")),
        &rig.host,
    );
    rig.touch(false);
    rig.advance(FRAME_RATE_HOLD);
    rig.frame();
    assert_eq!(
        rig.demands(),
        [FrameRateDemand::Active, FrameRateDemand::Idle],
        "the failed item forgot that the window was told Active, so the release never came"
    );
}

#[test]
fn finite_motion_track_holds_high_frame_rate_and_releases_after_settling() {
    use flui_foundation::ChangeNotifier;
    use flui_widgets::{AnimatedBuilder, AnimatedOpacity, SizedBox};

    let trigger = Rc::new(ChangeNotifier::new());
    let opacity = Rc::new(Cell::new(0.0_f64));
    let root = AnimatedBuilder::new(
        Rc::clone(&trigger) as Rc<dyn flui_foundation::Listenable>,
        {
            let opacity = Rc::clone(&opacity);
            move || AnimatedOpacity::new(opacity.get()).child(SizedBox::new(100.0, 100.0))
        },
    );

    let rig = Rig::hosted_with_root(ScriptedHost::new().tracking_frame_rate_demand(), &root);

    // Retarget opacity so a finite raster-side MotionTrack runs over 200ms.
    rig.window
        .test_callback(
            Box::new(move |_| {
                opacity.set(1.0);
                trigger.notify_listeners();
            }),
            &rig.host,
        )
        .expect("retarget");
    rig.frame();
    assert_eq!(
        rig.demands(),
        [FrameRateDemand::Active],
        "raster-side motion track asks for high frame rate"
    );
    assert!(
        rig.next_wake().is_some(),
        "governor schedules recheck deadline at track rest"
    );

    // Advance past the 200ms track rest: governor rechecks, sees track settled,
    // and arms the FRAME_RATE_HOLD release deadline.
    rig.advance(Duration::from_millis(250));
    rig.frame();
    assert_eq!(
        rig.demands(),
        [FrameRateDemand::Active],
        "demand stays active during FRAME_RATE_HOLD after track settles"
    );

    // Advance past FRAME_RATE_HOLD: governor releases Active -> Idle.
    rig.advance(FRAME_RATE_HOLD);
    rig.frame();
    assert_eq!(
        rig.demands(),
        [FrameRateDemand::Active, FrameRateDemand::Idle],
        "demand releases to Idle after track settles and FRAME_RATE_HOLD elapses"
    );
}
