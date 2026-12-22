//! Contract tests for `window.screenshot` through `UiRuntime` (ADR-0472 §4).

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::task::Waker;

use flui_foundation::ManualClock;
use flui_protocol::{
    error::ErrorCode,
    framing::{BlobId, Frame},
    geometry::LogicalRect,
    method,
    session::{AppDescription, ClientRole},
    window::{CaptureSource, ScreenshotParams},
};
use flui_runtime::{
    agent::{Limits, Service, ServiceConfig, Session},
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
        .dev_agent_window(runtime.active_presentation_for_test())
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

/// Over a conversation each `window.screenshot` is its answer's line and, right behind it, the
/// PNG that line announces: numbered from 1, as long as it says, and holding the host's pixels.
/// An answer to a later request comes after both.
#[test]
fn a_conversation_sends_the_png_its_answer_announces() {
    let pixels = [[10, 20, 30, 255], [40, 50, 60, 255]].concat().repeat(4);
    let scripted = Rc::new(RefCell::new(WindowSnapshotAnswer::Pixels(
        WindowSnapshotPixels::new(WindowSnapshotFormat::Bgra8Srgb, 4, 2, pixels, 7),
    )));
    let (runtime, agent, _window) = build_runtime_with_snapshot(Some(scripted));
    let _ = runtime.drain_commands();
    let service = Service::new(ServiceConfig {
        records_native: false,
        serves_window_screenshot: true,
        token: TOKEN.to_owned(),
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
            bytes: first_png,
        },
        Frame::Line(second),
        Frame::Payload {
            id: second_id,
            bytes: second_png,
        },
    ] = frames.as_slice()
    else {
        panic!("each answer is followed by its payload: {frames:?}");
    };
    for (request, line, number, id, png) in [
        (2, first, 1, first_id, first_png),
        (3, second, 2, second_id, second_png),
    ] {
        let answer = serde_json::from_slice::<Value>(line).expect("JSON");
        assert_eq!(answer["id"], json!(request), "{answer}");
        let result = &answer["result"];
        assert_eq!(
            result["blob"],
            json!({ "id": number, "bytes": png.len(), "media": "image/png" }),
        );
        assert_eq!(*id, BlobId::new(number));
        assert_eq!(result.get("pixels"), None, "the pixels are not in the line");
        assert_eq!(
            (&result["width"], &result["height"]),
            (&json!(4), &json!(2))
        );
        let mut reader = png::Decoder::new(std::io::Cursor::new(png))
            .read_info()
            .expect("a PNG");
        let mut decoded = vec![0; reader.output_buffer_size().expect("a small image")];
        let info = reader.next_frame(&mut decoded).expect("its pixels");
        assert_eq!((info.width, info.height), (4, 2));
        assert_eq!(
            decoded,
            [[30, 20, 10, 255], [60, 50, 40, 255]].concat().repeat(4)
        );
    }
}
