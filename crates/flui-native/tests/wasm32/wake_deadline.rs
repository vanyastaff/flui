//! The web loop arms a page timer for `AppHandler::wake_deadline` while its
//! animation-frame loop stands idle, requests a frame when the deadline comes
//! due, and does not re-arm the same instant when `WindowHandler::frame_requested`
//! declines to run a frame.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use flui_native::WindowOpen;
use flui_platform::{FrameRequestOutcome, WindowOptions};
use flui_testing::window_handler::RecordingWindowHandler;
use wasm_bindgen::prelude::*;
use wasm_bindgen_test::wasm_bindgen_test;

use super::display::{Probe, Running, install_probe, queued_frames, run_frames, settle};

#[wasm_bindgen(inline_js = r#"
export function waitMillis(ms) {
    return new Promise(resolve => setTimeout(resolve, ms));
}
"#)]
extern "C" {
    #[wasm_bindgen(js_name = waitMillis)]
    fn wait_millis(ms: i32) -> js_sys::Promise;
}

async fn sleep_ms(ms: i32) {
    wasm_bindgen_futures::JsFuture::from(wait_millis(ms))
        .await
        .expect("page timer wait");
}

#[wasm_bindgen_test]
async fn web_wake_deadline_requests_a_frame_while_idle() {
    install_probe("none");
    let _probe = Probe;
    let running = Running::start();
    settle().await;

    let handler = RecordingWindowHandler::new();
    let window = {
        let owner = running.owner.borrow();
        match owner
            .as_ref()
            .expect("owner")
            .open_window(WindowOptions::default(), handler.clone())
            .expect("window")
        {
            WindowOpen::Ready(window) => window,
            WindowOpen::Pending(_) => panic!("a Web window opens at once"),
        }
    };

    // Settle the display period measurement so the RAF loop stands completely idle.
    let mut clock_ms = run_frames(0.0, 16.667, 45);
    settle().await;
    assert_eq!(queued_frames(), 0, "the RAF loop is idle once nothing asks");

    // Simulate a dropped frame that arms a 15ms retry backoff without asking
    // for an immediate animation frame.
    let frames_seen = Rc::new(Cell::new(0usize));
    let counted = Rc::clone(&frames_seen);
    let log_for_frame = Rc::clone(&running.log);
    handler.react_to_frame_outcome(move |_| {
        let step = counted.get() + 1;
        counted.set(step);
        if step == 1 {
            log_for_frame
                .answer_deadline(Some(web_time::Instant::now() + Duration::from_millis(15)));
            FrameRequestOutcome::Failed
        } else {
            log_for_frame.answer_deadline(None);
            FrameRequestOutcome::Produced
        }
    });

    window.redraw_requester().request_redraw();
    settle().await;
    assert_eq!(queued_frames(), 1, "the initial redraw queues one RAF");
    clock_ms = run_frames(clock_ms, 16.667, 1);
    settle().await;
    assert_eq!(frames_seen.get(), 1, "the failed frame ran");
    assert_eq!(
        queued_frames(),
        0,
        "no animation frame is queued while the backoff waits"
    );

    // Wait past the 15ms wake deadline: the page timer resumes the RAF loop.
    sleep_ms(30).await;
    settle().await;
    assert_eq!(
        queued_frames(),
        1,
        "the wake deadline timer queued an animation frame while idle"
    );
    let _ = run_frames(clock_ms, 16.667, 1);
    settle().await;
    assert_eq!(frames_seen.get(), 2, "the retry frame ran after the wake");
    assert_eq!(queued_frames(), 0, "the loop returns to idle once served");

    drop(window);
    running.quit();
    settle().await;
}
