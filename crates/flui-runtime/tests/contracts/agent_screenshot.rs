//! Contract tests for `window.screenshot` through `UiRuntime` (ADR-0472 §4).

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::task::Waker;

use flui_foundation::ManualClock;
use flui_foundation::trail::Trail;
use flui_protocol::{
    error::ErrorCode,
    framing::{BlobId, Frame},
    geometry::LogicalRect,
    method,
    session::{AppDescription, ClientRole, Epoch},
    window::{CaptureSource, ScreenshotParams},
};
use flui_runtime::{
    agent::{Limits, Service, ServiceConfig, Session, Status},
    snapshot::{
        WindowSnapshotAnswer, WindowSnapshotFormat, WindowSnapshotPixels, WindowSnapshotRefusal,
    },
    ui_runtime::{RuntimeHostServices, UiRuntime},
};
use flui_view::dev_agent::AgentWindow;
use serde_json::{Value, json};
use web_time::Instant;

use crate::agent_wire::{TOKEN, greeted, line};

fn build_runtime_with_snapshot(
    answer: Option<Rc<RefCell<WindowSnapshotAnswer>>>,
) -> (
    UiRuntime,
    AgentWindow,
    Rc<dyn flui_platform::PlatformWindow>,
) {
    let window = crate::owner_publication::window();
    let platform_window = Rc::clone(window.window());
    let clock = ManualClock::new();
    let fonts = flui_painting::FontCollection::new();
    let mut services = RuntimeHostServices::new(
        Arc::new(|| {}),
        Arc::new(AtomicBool::new(false)),
        &fonts,
        flui_scheduler::ClockSource::Manual(clock),
    );
    if let Some(scripted) = answer {
        services = services.with_window_snapshot(move |_address, _region, cb| {
            cb(scripted.borrow().clone());
        });
    }
    let runtime = UiRuntime::try_new(window, 2.0, services).expect("runtime builds");
    let agent = runtime
        .dev_agent_window(runtime.active_presentation_for_test(), &Trail::new())
        .expect("agent window");
    (runtime, agent, platform_window)
}

/// `window.screenshot` answers `CaptureSource::Presented` with the pixels as 8-bit
/// sRGB RGBA and maps refusal kinds to protocol error codes; a host
/// without a snapshot handler (headless) keeps answering `not_supported`
/// (ADR-0472 §4).
#[test]
fn window_screenshot_answers_through_the_runtime() {
    // 1. Headless host (no snapshot handler) answers NotSupported.
    {
        let (runtime, agent, _win) = build_runtime_with_snapshot(None);
        let mut lease_reply = agent.lease(ClientRole::Driver).expect("open lease");
        let _ = runtime.drain_commands();
        let lease = lease_reply
            .try_take()
            .expect("lease ready")
            .expect("lease ok");
        let mut reply = lease
            .call::<method::WindowScreenshot>(ScreenshotParams::new(agent.id()))
            .expect("call queued");
        let _ = runtime.drain_commands();
        let err = reply
            .try_take()
            .expect("answered")
            .expect_err("headless refuses");
        assert_eq!(err.code, ErrorCode::NotSupported);
    }

    // 2. Live host with snapshot handler answers Presented + 8-bit sRGB pixels,
    //    and maps zero-area region / refusals to protocol error codes.
    let scripted = Rc::new(RefCell::new(WindowSnapshotAnswer::Pixels(
        WindowSnapshotPixels::new(
            WindowSnapshotFormat::Bgra8Srgb,
            4,
            2,
            [10, 20, 30, 255].repeat(8),
            7,
        ),
    )));
    let (runtime, agent, _win) = build_runtime_with_snapshot(Some(Rc::clone(&scripted)));
    let _ = runtime.drain_commands();
    let mut lease_reply = agent.lease(ClientRole::Driver).expect("open lease");
    let _ = runtime.drain_commands();
    let lease = lease_reply
        .try_take()
        .expect("lease ready")
        .expect("lease ok");

    // Success path: CaptureSource::Presented, 4x2x4 = 32 bytes sRGB RGBA, frame 7.
    let mut reply = lease
        .call::<method::WindowScreenshot>(ScreenshotParams::new(agent.id()))
        .expect("call queued");
    let _ = runtime.drain_commands();
    let shot = reply
        .try_take()
        .expect("answered")
        .expect("screenshot succeeds");
    assert_eq!(shot.source, CaptureSource::Presented);
    assert_eq!((shot.width, shot.height), (4, 2));
    assert_eq!(shot.frame, Some(7));
    assert_eq!(shot.pixels.as_rgba8(), [30, 20, 10, 255].repeat(8));

    // Zero-area region is refused invalid_argument before calling the host.
    let mut bad_params = ScreenshotParams::new(agent.id());
    bad_params.region = Some(LogicalRect::new(1.0, 1.0, 0.0, 10.0));
    let mut reply = lease
        .call::<method::WindowScreenshot>(bad_params)
        .expect("call queued");
    let _ = runtime.drain_commands();
    let err = reply.try_take().expect("answered").expect_err("zero area");
    assert_eq!(err.code, ErrorCode::InvalidArgument);

    // A region past the window's edge is captured as far as the window goes, and the answer says
    // which part that is; one outside the window has no part.
    let ask = |region: LogicalRect| {
        let mut params = ScreenshotParams::new(agent.id());
        params.region = Some(region);
        let mut reply = lease
            .call::<method::WindowScreenshot>(params)
            .expect("call queued");
        let _ = runtime.drain_commands();
        reply.try_take().expect("answered")
    };
    for (region, held) in [
        (
            LogicalRect::new(-5.0, -5.0, 15.0, 10.0),
            LogicalRect::new(0.0, 0.0, 10.0, 5.0),
        ),
        // Inside: as it was asked for, though 0.1 + 0.2 - 0.1 is not 0.2.
        (
            LogicalRect::new(0.1, 0.1, 0.2, 0.2),
            LogicalRect::new(0.1, 0.1, 0.2, 0.2),
        ),
        // Past what device pixels count to, with the window inside.
        (
            LogicalRect::new(-4.0e9, -4.0e9, 8.0e9, 4.0e9 + 5.0),
            LogicalRect::new(0.0, 0.0, 800.0, 5.0),
        ),
    ] {
        let shot = ask(region).expect("part of the window");
        assert_eq!(shot.region, Some(held), "{region:?}");
    }
    for outside in [
        LogicalRect::new(1.0e6, 0.0, 10.0, 10.0),
        LogicalRect::new(0.0, -20.0, 10.0, 20.0),
    ] {
        let err = ask(outside).expect_err("no part of the window");
        assert_eq!(err.code, ErrorCode::InvalidArgument, "{outside:?}");
        assert!(err.message.contains("outside the window"), "{err:?}");
    }

    // Refusal mapping: NoImage/DeviceLost -> Gone, TimedOut -> Timeout, Busy -> Busy.
    for (refusal, expected_code) in [
        (WindowSnapshotRefusal::NoImage, ErrorCode::Gone),
        (WindowSnapshotRefusal::DeviceLost, ErrorCode::Gone),
        (WindowSnapshotRefusal::TimedOut, ErrorCode::Timeout),
        (WindowSnapshotRefusal::Busy, ErrorCode::Busy),
    ] {
        *scripted.borrow_mut() = WindowSnapshotAnswer::Refused(refusal);
        let mut reply = lease
            .call::<method::WindowScreenshot>(ScreenshotParams::new(agent.id()))
            .expect("call queued");
        let _ = runtime.drain_commands();
        let err = reply.try_take().expect("answered").expect_err("refused");
        assert_eq!(err.code, expected_code, "refusal {refusal:?}");
    }
}

/// A capture leaves the runtime as 8-bit sRGB whatever format the host drew
/// in: every channel of every pixel in its place and rounded, one past the
/// narrow range cut at its end (ADR-0470, ADR-0472 §4). Bytes that are not
/// the image's size are refused, short or long.
#[test]
fn a_snapshot_of_every_format_converts_to_rgba8_srgb() {
    let half = flui_foundation::half_float::encode;
    // `encode` cuts an infinity at the greatest finite half, so the bits of
    // what a target can hold past it are written out.
    let (infinity, minus_infinity, not_a_number) = (0x7C00_u16, 0xFC00_u16, 0x7E00_u16);
    let halves: Vec<u8> = [
        half(-0.25),
        half(0.5),
        half(1.75),
        half(1.0),
        not_a_number,
        infinity,
        minus_infinity,
        half(0.25),
    ]
    .into_iter()
    .flat_map(u16::to_le_bytes)
    .collect();
    let packed: Vec<u8> = [[701_u32, 512, 300, 1], [1023, 0, 1023, 3]]
        .into_iter()
        .flat_map(|[r, g, b, a]| (r | (g << 10) | (b << 20) | (a << 30)).to_le_bytes())
        .collect();
    let bytes = vec![10, 20, 30, 40, 50, 60, 70, 80];
    for (format, bytes, expected) in [
        (
            WindowSnapshotFormat::Rgba8Srgb,
            bytes.clone(),
            bytes.clone(),
        ),
        (
            WindowSnapshotFormat::Bgra8Srgb,
            bytes,
            vec![30, 20, 10, 40, 70, 60, 50, 80],
        ),
        (
            WindowSnapshotFormat::Rgba16Float,
            halves,
            vec![0, 128, 255, 255, 0, 255, 0, 64],
        ),
        (
            WindowSnapshotFormat::Rgb10a2Unorm,
            packed,
            vec![175, 128, 75, 85, 255, 0, 255, 255],
        ),
    ] {
        let converted = |bytes| WindowSnapshotPixels::new(format, 2, 1, bytes, 1).to_rgba8_srgb();
        let mut short = bytes.clone();
        short.pop();
        let mut long = bytes.clone();
        long.push(0);
        assert_eq!(converted(bytes), Some(expected), "{format:?}");
        assert_eq!(converted(short), None, "{format:?}: a byte short");
        assert_eq!(converted(long), None, "{format:?}: a byte long");
    }
}

/// Over a conversation each `window.screenshot` is its answer's line and, right behind it, the
/// payload that line announces: numbered from 1, as long as it says, and holding the host's pixels.
/// An answer to a later request comes after both.
#[test]
fn a_conversation_sends_the_pixels_its_answer_announces() {
    let pixels = [[10, 20, 30, 255], [40, 50, 60, 255]].concat().repeat(4);
    let scripted = Rc::new(RefCell::new(WindowSnapshotAnswer::Pixels(
        WindowSnapshotPixels::new(WindowSnapshotFormat::Bgra8Srgb, 4, 2, pixels, 7),
    )));
    let (runtime, agent, _window) = build_runtime_with_snapshot(Some(scripted));
    let _ = runtime.drain_commands();
    let service = Service::new(ServiceConfig {
        records_native: false,
        config: None,
        serves_window_screenshot: true,
        read_heap: None,
        token: TOKEN.to_owned(),
        epoch: "0000001".parse::<Epoch>().expect("an epoch"),
        app: AppDescription::new("captured", "headless"),
        limits: Limits::default(),
        on_driver_gone: None,
    });
    service.window_opened(agent);
    let now = Instant::now();
    let waker = Waker::noop();
    let mut session = greeted(&service, now, waker);
    session.receive(
        &line(&json!({ "id": 1, "method": "window.list", "params": {} })),
        now,
    );
    // The hello's lease and each request are answered on the window's thread, a drain later.

    let settle = |session: &mut Session| {
        for _ in 0..4 {
            session.poll(now, waker);
            let _ = runtime.drain_commands();
        }
        std::iter::from_fn(|| session.transmit()).collect::<Vec<_>>()
    };
    let listed = settle(&mut session);
    let [Frame::Line(listed)] = listed.as_slice() else {
        panic!("one line lists the windows: {listed:?}");
    };
    let window =
        serde_json::from_slice::<Value>(listed).expect("JSON")["result"]["windows"][0].take();
    let request = |id: u32| {
        line(&json!({ "id": id, "method": "window.screenshot", "params": { "window": window } }))
    };
    session.receive(&[request(2), request(3)].concat(), now);
    let frames = settle(&mut session);

    let [
        Frame::Line(first),
        Frame::Payload {
            id: first_id,
            bytes: first_rows,
        },
        Frame::Line(second),
        Frame::Payload {
            id: second_id,
            bytes: second_rows,
        },
    ] = frames.as_slice()
    else {
        panic!("each answer is followed by its payload: {frames:?}");
    };
    for (request, line, number, id, rows) in [
        (2, first, 1, first_id, first_rows),
        (3, second, 2, second_id, second_rows),
    ] {
        let answer = serde_json::from_slice::<Value>(line).expect("JSON");
        assert_eq!(answer["id"], json!(request), "{answer}");
        let result = &answer["result"];
        assert_eq!(
            result["blob"],
            json!({ "id": number, "bytes": rows.len(), "media": "image/x-rgba8" }),
        );
        assert_eq!(*id, BlobId::new(number));
        assert_eq!(result.get("pixels"), None, "the pixels are not in the line");
        assert_eq!(
            (&result["width"], &result["height"]),
            (&json!(4), &json!(2))
        );
        assert_eq!(
            *rows,
            [[30, 20, 10, 255], [60, 50, 40, 255]].concat().repeat(4)
        );
    }
}

/// A conversation with a window whose capture is `width` by `height` pixels, and the runtime that
/// answers it; the window's handle.
fn conversation(width: u32, height: u32) -> (UiRuntime, Session, Value) {
    let bytes = vec![0; usize::try_from(width * height * 4).expect("a size in memory")];
    let scripted = Rc::new(RefCell::new(WindowSnapshotAnswer::Pixels(
        WindowSnapshotPixels::new(WindowSnapshotFormat::Bgra8Srgb, width, height, bytes, 1),
    )));
    let (runtime, agent, _window) = build_runtime_with_snapshot(Some(scripted));
    let _ = runtime.drain_commands();
    let window = json!(agent.id());
    let service = Service::new(ServiceConfig {
        records_native: false,
        config: None,
        serves_window_screenshot: true,
        read_heap: None,
        token: TOKEN.to_owned(),
        epoch: "0000001".parse::<Epoch>().expect("an epoch"),
        app: AppDescription::new("captured", "headless"),
        limits: Limits::default(),
        on_driver_gone: None,
    });
    service.window_opened(agent);
    let session = greeted(&service, Instant::now(), Waker::noop());
    (runtime, session, window)
}

/// Polls `session` and drains `runtime` until every request it took is answered.
fn settle(runtime: &UiRuntime, session: &mut Session) {
    for _ in 0..4 {
        session.poll(Instant::now(), Waker::noop());
        let _ = runtime.drain_commands();
    }
}

/// A capture longer than any client reads is refused with what to do about it, and nothing
/// follows the refusal: a client that met its header would have to give the conversation up.
#[test]
fn a_capture_longer_than_a_client_reads_is_refused() {
    // One row past the 64 MiB a payload holds.
    let (runtime, mut session, window) = conversation(4096, 4097);
    let request = json!({ "id": 1, "method": "window.screenshot", "params": { "window": window } });
    session.receive(&line(&request), Instant::now());
    settle(&runtime, &mut session);
    let frames = std::iter::from_fn(|| session.transmit()).collect::<Vec<_>>();
    let [Frame::Line(refusal)] = frames.as_slice() else {
        panic!("one line refuses it: {frames:?}");
    };
    let refusal = serde_json::from_slice::<Value>(refusal).expect("JSON");
    assert_eq!(refusal["error"]["code"], "platform", "{refusal}");
    assert!(
        refusal["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("name a region")),
        "{refusal}"
    );
}

/// The answer that finds a client reading nothing closes the conversation, and its payload goes
/// with it. Fails if the payload is queued on the closed conversation, which would then write a
/// header no line announced.
#[test]
fn a_payload_is_not_sent_on_a_conversation_its_answer_closed() {
    let (runtime, mut session, window) = conversation(2, 1);
    let request = json!({ "id": 1, "method": "window.screenshot", "params": { "window": window } });
    session.receive(&line(&request), Instant::now());
    // As many refusals as a client may leave unread, each a line it has yet to take.
    for _ in 0..1024 {
        session.receive(b"not a request\n", Instant::now());
    }
    assert_eq!(session.status(), Status::Open, "at the bound, not past it");
    settle(&runtime, &mut session);
    assert_eq!(session.status(), Status::Closed, "the answer was one more");
    assert_eq!(session.transmit(), None, "nothing is left to send");
}
