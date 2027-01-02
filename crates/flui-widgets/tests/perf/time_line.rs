//! What a window's time line costs on a screen of 2000 nodes (ADR-0603).
//!
//! Each node in the screen builds, lays out and paints on every measured frame while a
//! `perf.start { timeline: true }` span is open, recording 6000+ events per frame into the
//! window's [`WorkTrack`]. The steady-state frame is measured after warm-up frames have
//! allocated the ring and subject table, so the scenario holds both the frame's work and its
//! heap and instruction cost.

use std::task::Waker;
use std::time::{Duration, Instant};

use flui_foundation::testing::CountingWaker;
use flui_painting::styling::Color;
use flui_protocol::framing::Frame;
use flui_protocol::session::{AppDescription, Epoch};
use flui_protocol::version::PROTOCOL_VERSION;
use flui_runtime::agent::{Limits, Service, ServiceConfig, Session};
use flui_testing::fixture::SharedSignal;
use flui_testing::host::{HeadlessDevAgent, HeadlessHost, HeadlessWindow};
use flui_testing::perf::measure;
use flui_view::dev_agent::{AgentWindow, DevAgentHook};
use flui_widgets::prelude::*;
use flui_widgets::{ColoredBox, Column, SizedBox};

use super::baseline;

/// One 60 Hz frame of virtual time.
const FRAME: Duration = Duration::from_nanos(16_666_667);

/// 1000 cells, each a stateful element over a `SizedBox` and a `ColoredBox`:
/// 2000 render objects that lay out and paint, plus 1000 element rebuilds,
/// producing over 6000 time-line events per frame.
const CELLS: usize = 1000;

/// Warm-up frames presented after `perf.start { timeline: true }` so the ring
/// buffer and subject table are allocated before the measured window opens.
const WARM_FRAMES: u32 = 2;

/// Measured frames inside the perf window.
const MEASURED_FRAMES: u32 = 2;

/// Maximum pumps to wait for an agent RPC reply.
const RPC_PUMPS: usize = 64;

const TOKEN: &str = "a-token-long-enough-for-the-launch-0123456789";

#[derive(Clone, StatelessView)]
struct Cell {
    index: usize,
    tick: Signal<u32>,
}

impl StatelessView for Cell {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let tick = self.tick.get(ctx);
        let height = if (tick & 1) == 0 { 2.0 } else { 3.0 };
        let shade = ((self.index as u32 + tick) & 0xFF) as u8;
        SizedBox::new(20.0, height).child(ColoredBox::new(Color::rgb(shade, 80, 120)))
    }
}

#[derive(Clone, StatefulView)]
struct TwoThousandNodeScreen {
    tick: SharedSignal<u32>,
}

struct TwoThousandNodeScreenState {
    tick: Signal<u32>,
}

impl StatefulView for TwoThousandNodeScreen {
    type State = TwoThousandNodeScreenState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        TwoThousandNodeScreenState {
            tick: self.tick.bind(ctx),
        }
    }
}

impl ViewState<TwoThousandNodeScreen> for TwoThousandNodeScreenState {
    fn build(&self, _view: &TwoThousandNodeScreen, _ctx: &dyn BuildContext) -> impl IntoView {
        let children: Vec<_> = (0..CELLS)
            .map(|index| {
                Cell {
                    index,
                    tick: self.tick,
                }
                .boxed()
            })
            .collect();
        Column::new(children)
    }
}

struct Served(Service);

impl DevAgentHook for Served {
    fn attach(&mut self) -> bool {
        true
    }

    fn detach(&mut self) {
        self.0.stop();
    }

    fn window_opened(&mut self, window: AgentWindow) {
        self.0.window_opened(window);
    }
}

fn send_line(session: &mut Session, line: &str, now: Instant, waker: &Waker) {
    session.receive(line.as_bytes(), now);
    session.poll(now, waker);
}

fn drain_lines(session: &mut Session) -> Vec<String> {
    std::iter::from_fn(|| session.transmit())
        .map(|frame| match frame {
            Frame::Line(bytes) => String::from_utf8(bytes).expect("agent line is UTF-8"),
            payload @ Frame::Payload { .. } => panic!("unexpected binary payload: {payload:?}"),
        })
        .collect()
}

fn call_rpc(
    session: &mut Session,
    host: &mut HeadlessHost,
    waker: &Waker,
    id: u64,
    request_line: &str,
) -> String {
    let now = Instant::now();
    send_line(session, request_line, now, waker);
    let needle = format!("\"id\":{id}");
    for _ in 0..RPC_PUMPS {
        if let Some(reply) = drain_lines(session)
            .into_iter()
            .find(|line| line.contains(&needle))
        {
            return reply;
        }
        let _ = host.pump(Duration::ZERO);
        session.poll(now, waker);
    }
    panic!("agent RPC id={id} was not answered: {request_line}");
}

fn extract_first_window(window_list_reply: &str) -> String {
    let marker = "\"windows\":[\"";
    let start = window_list_reply
        .find(marker)
        .unwrap_or_else(|| panic!("window.list returned no window: {window_list_reply}"))
        + marker.len();
    let rest = &window_list_reply[start..];
    let end = rest
        .find('"')
        .unwrap_or_else(|| panic!("unterminated window handle: {window_list_reply}"));
    rest[..end].to_owned()
}

fn extract_last_seq(reply: &str) -> u64 {
    let marker = "\"seq\":";
    let pos = reply
        .rfind(marker)
        .unwrap_or_else(|| panic!("perf.read reply missing seq: {reply}"))
        + marker.len();
    let digits: String = reply[pos..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits
        .parse::<u64>()
        .unwrap_or_else(|e| panic!("invalid seq `{digits}` in reply: {e}"))
}

/// Recording a full-screen frame of 2000 render objects with `perf.start { timeline: true }`
/// keeps steady-state allocations and instructions within budget and drops no events.
#[test]
fn perf_time_line_2000_nodes() {
    let service = Service::new(ServiceConfig {
        records_native: false,
        config: None,
        serves_window_screenshot: false,
        read_heap: None,
        token: TOKEN.to_owned(),
        epoch: "0000001".parse::<Epoch>().expect("valid epoch"),
        app: AppDescription::new("time_line_2000_nodes", "headless"),
        limits: Limits::default(),
        on_driver_gone: None,
    });
    let mut agent = HeadlessDevAgent::attach(Served(service.clone()));
    // Tall enough that all 1000 cells (<= 3000 px) stay inside the window bounds.
    let mut host = HeadlessHost::new(HeadlessWindow::new(800, 4096)).with_dev_agent(&mut agent);

    let tick = SharedSignal::new(0u32);
    host.attach(&TwoThousandNodeScreen { tick: tick.clone() })
        .expect("mount 2000-node screen");
    let _ = host.pump(FRAME);

    let waker = Waker::from(CountingWaker::new().shared());
    let now = Instant::now();
    let mut session = service.accept(now).expect("accept agent session");
    let hello = format!(
        "{{\"hello\":{{\"token\":\"{TOKEN}\",\"protocol\":\"{PROTOCOL_VERSION}\",\"client\":\"perf\"}}}}\n"
    );
    send_line(&mut session, &hello, now, &waker);
    let welcome = drain_lines(&mut session);
    assert_eq!(welcome.len(), 1, "one hello reply: {welcome:?}");

    let listed = call_rpc(
        &mut session,
        &mut host,
        &waker,
        1,
        "{\"id\":1,\"method\":\"window.list\",\"params\":{}}\n",
    );
    let window = extract_first_window(&listed);

    let start_req = format!(
        "{{\"id\":2,\"method\":\"perf.start\",\"params\":{{\"window\":\"{window}\",\"timeline\":true}}}}\n"
    );
    let started = call_rpc(&mut session, &mut host, &waker, 2, &start_req);
    assert!(
        started.contains("\"result\""),
        "perf.start succeeded: {started}"
    );

    // Warm up the ring buffer and subject table before opening the measured window.
    for step in 1..=WARM_FRAMES {
        tick.set(step);
        let _ = host.pump(FRAME);
    }

    let (frames_presented, cost) = measure(|| {
        let mut presented = 0u32;
        for step in (WARM_FRAMES + 1)..=(WARM_FRAMES + MEASURED_FRAMES) {
            tick.set(step);
            if host.pump(FRAME).presented() {
                presented += 1;
            }
        }
        presented
    });

    let _held = baseline::baselines().hold_measured("time_line_2000_nodes", &[], &cost);

    // Verify outside the measured window that the time line recorded events with zero drops.
    let mut recorded_builds = 0usize;
    let mut recorded_layouts = 0usize;
    let mut recorded_paints = 0usize;
    let mut next_id = 3u64;
    let mut since: Option<u64> = None;
    loop {
        let read_req = match since {
            None => format!(
                "{{\"id\":{next_id},\"method\":\"perf.read\",\"params\":{{\"window\":\"{window}\",\"journal\":\"work\",\"max_entries\":256}}}}\n"
            ),
            Some(seq) => format!(
                "{{\"id\":{next_id},\"method\":\"perf.read\",\"params\":{{\"window\":\"{window}\",\"journal\":\"work\",\"since\":{seq},\"max_entries\":256}}}}\n"
            ),
        };
        let work_reply = call_rpc(&mut session, &mut host, &waker, next_id, &read_req);
        next_id += 1;
        assert!(
            work_reply.contains("\"result\""),
            "perf.read succeeded: {work_reply}"
        );
        assert!(
            work_reply.contains("\"dropped\":0"),
            "time line dropped no work entries: {work_reply}"
        );
        recorded_builds += work_reply.matches("\"build\"").count();
        recorded_layouts += work_reply.matches("\"layout\"").count();
        recorded_paints += work_reply.matches("\"paint\"").count();
        if !work_reply.contains("\"has_more\":true") {
            break;
        }
        since = Some(extract_last_seq(&work_reply));
    }
    let min_events = CELLS * (WARM_FRAMES + MEASURED_FRAMES) as usize;
    assert!(
        recorded_builds >= min_events,
        "expected >= {min_events} build events in time line, got {recorded_builds}"
    );
    assert!(
        recorded_layouts >= 2 * min_events,
        "expected >= {} layout events in time line, got {recorded_layouts}",
        2 * min_events
    );
    assert!(
        recorded_paints >= 2 * min_events,
        "expected >= {} paint events in time line, got {recorded_paints}",
        2 * min_events
    );

    let stop_req = format!(
        "{{\"id\":{next_id},\"method\":\"perf.stop\",\"params\":{{\"window\":\"{window}\"}}}}\n"
    );
    let stopped = call_rpc(&mut session, &mut host, &waker, next_id, &stop_req);
    assert!(
        stopped.contains("\"result\""),
        "perf.stop succeeded: {stopped}"
    );

    assert_eq!(
        frames_presented, MEASURED_FRAMES,
        "every measured frame presented"
    );
    // Steady-state time-line recording allocates nothing per event; a per-event
    // heap allocation at 6000+ events/frame would blow past this ceiling.
    let max_allocations = 4 * (CELLS as u64) * u64::from(MEASURED_FRAMES);
    assert!(
        cost.heap().allocations <= max_allocations,
        "expected <= {max_allocations} allocations across {MEASURED_FRAMES} frames, got {}",
        cost.heap().allocations
    );
}
