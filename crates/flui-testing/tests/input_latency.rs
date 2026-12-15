//! Input-to-present latency on the headless host's virtual clock (ADR-0347, ADR-0238 §10): a
//! touch, the frame that draws it and the platform's report that the frame was shown, measured by
//! the agent's `perf.start` and `perf.stop` as a device run measures it.

use std::sync::Arc;
use std::time::Duration;

use flui_foundation::geometry::Offset;
use flui_foundation::sync::CrossThreadMutex;
use flui_interaction::events::{PointerKind, make_down_event_for_id, make_up_event_for_id};
use flui_interaction::ids::PointerId;
use flui_interaction::pointer::HitTestBehavior;
use flui_platform::{EventTime, PlatformInput, RefreshPeriod};
use flui_protocol::method::{PerfStart, PerfStop};
use flui_protocol::perf::{Latency, PerfReport, PerfStartParams};
use flui_protocol::session::{ClientRole, WindowParams};
use flui_testing::host::{HeadlessDevAgent, HeadlessHost, HeadlessWindow};
use flui_testing::widgets::SharedSignal;
use flui_view::dev_agent::{AgentWindow, DevAgentHook, WindowLease};
use flui_view::prelude::*;
use flui_widgets::{Listener, SizedBox};

/// The refresh period of the headless display, and the pump's step.
const REFRESH: Duration = Duration::from_millis(16);

/// Keeps every window the host hands it.
struct Windows(Arc<CrossThreadMutex<Vec<AgentWindow>>>);

impl DevAgentHook for Windows {
    fn attach(&mut self) -> bool {
        true
    }

    fn window_opened(&mut self, window: AgentWindow) {
        self.0.lock().push(window);
    }
}

/// A box whose side grows by one with each touch down and up, so each touch is drawn.
#[derive(Clone, StatefulView)]
struct Pressed {
    touches: SharedSignal<u32>,
}

struct PressedState {
    touches: Signal<u32>,
}

impl StatefulView for Pressed {
    type State = PressedState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        PressedState {
            touches: self.touches.bind(ctx),
        }
    }
}

impl ViewState<Pressed> for PressedState {
    fn build(&self, _view: &Pressed, ctx: &dyn BuildContext) -> impl IntoView {
        let (down, up) = (self.touches, self.touches);
        Listener::new()
            .behavior(HitTestBehavior::Opaque)
            .on_pointer_down(move |ctx, _| down.update(ctx, |touches| *touches += 1))
            .on_pointer_up(move |ctx, _| up.update(ctx, |touches| *touches += 1))
            .child(SizedBox::square(100.0 + f64::from(self.touches.get(ctx))))
    }
}

/// A host on `window` showing [`Pressed`], its agent and the agent's lease on the window.
fn served(window: HeadlessWindow) -> (HeadlessHost, HeadlessDevAgent, WindowLease) {
    let windows = Arc::new(CrossThreadMutex::new(Vec::new()));
    let mut agent = HeadlessDevAgent::attach(Windows(Arc::clone(&windows)));
    let mut host = HeadlessHost::new(window).with_dev_agent(&mut agent);
    host.attach(&Pressed {
        touches: SharedSignal::new(0),
    })
    .expect("a fresh host has no root");
    let _ = host.pump(REFRESH);
    let window = windows
        .lock()
        .last()
        .cloned()
        .expect("the host handed the agent its window");
    // An observer's lease: perf only reads.
    let lease = host
        .lease(&window, ClientRole::Observer)
        .expect("an open window admits an observer");
    (host, agent, lease)
}

/// The time on the event timeline: since the host's clock started.
fn now(host: &HeadlessHost) -> EventTime {
    EventTime::from_nanos(u64::try_from(host.clock().elapsed().as_nanos()).expect("test time fits"))
}

/// A touch of pointer 1, down or up, routed now.
fn touch(host: &HeadlessHost, down: bool) {
    let id = PointerId::try_from(1).expect("nonzero pointer");
    let at = Offset::new(50.0, 50.0);
    let event = if down {
        make_down_event_for_id(id, at, PointerKind::Touch)
    } else {
        make_up_event_for_id(id, at, PointerKind::Touch)
    };
    host.dispatch(PlatformInput::Pointer(event.expect("finite position")));
}

/// `perf.start` through `lease`, answered at the next pump.
fn start(host: &mut HeadlessHost, lease: &WindowLease) {
    let mut answer = lease
        .call::<PerfStart>(PerfStartParams::new(lease.window()))
        .expect("the inbox has room");
    let _ = host.pump(Duration::ZERO);
    answer
        .try_take()
        .expect("answered at the pump")
        .expect("the span starts");
}

/// `perf.stop` through `lease`, answered at the next pump.
fn stop(host: &mut HeadlessHost, lease: &WindowLease) -> PerfReport {
    let mut answer = lease
        .call::<PerfStop>(WindowParams::new(lease.window()))
        .expect("the inbox has room");
    let _ = host.pump(Duration::ZERO);
    answer
        .try_take()
        .expect("answered at the pump")
        .expect("the span reports")
}

/// Three touches, each drawn by the frame a refresh after it and shown `shown_after` after the
/// touch, the report riding the next frame's request; the span's input latency.
fn touches_shown_after(window: HeadlessWindow, shown_after: Duration) -> Option<Latency> {
    let (mut host, _agent, lease) = served(window);
    start(&mut host, &lease);
    let refresh = RefreshPeriod::try_from(REFRESH).expect("a refresh period");
    for down in [true, false, true] {
        let touched = now(&host);
        touch(&host, down);
        let _ = host.pump(REFRESH);
        let drew = host.sink().last_presented().expect("the touch's frame");
        let _reported = host.report_presented(drew, touched + shown_after, Some(refresh));
        let _ = host.pump(REFRESH);
    }
    stop(&mut host, &lease).input_to_present
}

/// `ms` milliseconds as every percentile of a distribution.
fn all_at(ms: f64) -> flui_protocol::perf::Distribution {
    flui_protocol::perf::Distribution::new(ms, ms, ms, ms, ms)
}

/// On the virtual clock each touch waits one refresh for the frame that draws it, the frame's
/// work takes no virtual time, and the showing comes 24 ms after the touch: 16 ms of input
/// delay, 8 ms from the submit to the showing, 24 ms in all, for each of the three.
#[test]
fn a_touch_reports_its_latency_to_the_showing_of_its_frame() {
    let latency = touches_shown_after(
        HeadlessWindow::new(200, 200).with_presentation_reports(),
        Duration::from_millis(24),
    )
    .expect("the touches' frames were shown");
    assert_eq!(latency.total, all_at(24.0), "{latency:#?}");
    assert_eq!(latency.input_delay, all_at(16.0), "{latency:#?}");
    assert_eq!(latency.processing, all_at(0.0), "{latency:#?}");
    assert_eq!(latency.presentation_delay, all_at(8.0), "{latency:#?}");
}

/// A window whose host reports no presentation reports no input latency: the submit is not
/// taken for the showing.
#[test]
fn a_window_that_reports_no_presentation_reports_no_input_latency() {
    let latency = touches_shown_after(HeadlessWindow::new(200, 200), Duration::from_millis(24));
    assert_eq!(latency, None);
}

/// A `perf.stop` the window's inbox holds when the request carrying a showing arrives counts that
/// showing: the frame was shown before the stop was served.
#[test]
fn a_showing_that_comes_with_perf_stop_counts() {
    let (mut host, _agent, lease) =
        served(HeadlessWindow::new(200, 200).with_presentation_reports());
    start(&mut host, &lease);
    let touched = now(&host);
    touch(&host, true);
    let _ = host.pump(REFRESH);
    let drew = host.sink().last_presented().expect("the touch's frame");
    let refresh = RefreshPeriod::try_from(REFRESH).expect("a refresh period");
    assert!(host.report_presented(drew, touched + Duration::from_millis(24), Some(refresh)));
    let mut answer = lease
        .call::<PerfStop>(WindowParams::new(lease.window()))
        .expect("the inbox has room");
    let _ = host.pump(REFRESH);
    let report = answer
        .try_take()
        .expect("answered at the pump")
        .expect("the span reports");
    let latency = report
        .input_to_present
        .expect("the touch's frame was shown");
    assert_eq!(latency.total, all_at(24.0), "{latency:#?}");
}

/// Each shown frame traces its showing: one `frame_shown` event per touch, 24 ms from the touch
/// to the showing and 8 ms from the submit, as `perf.stop` measures them.
#[test]
fn a_shown_frame_traces_its_input_latency() {
    let (latency, log) = flui_testing::log_capture::capture(|| {
        touches_shown_after(
            HeadlessWindow::new(200, 200).with_presentation_reports(),
            Duration::from_millis(24),
        )
    });
    assert!(latency.is_some(), "the touches' frames were shown");
    let shown: Vec<_> = log
        .records()
        .iter()
        .filter(|record| {
            record.target == "flui.frame" && record.field("event") == Some("frame_shown")
        })
        .map(|record| {
            (
                record.field("input_count"),
                record.field("input_to_shown_max_us"),
                record.field("submit_to_shown_us"),
            )
        })
        .collect();
    assert_eq!(shown, vec![(Some("1"), Some("24000"), Some("8000")); 3]);
}
