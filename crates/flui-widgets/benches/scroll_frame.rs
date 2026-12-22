//! What a scrolled frame costs the UI thread, with nothing reading the window and with a screen
//! reader on.
//!
//! The question: over a page of rows of text, how long does a frame that scrolls it by a few
//! pixels take, and how much of it is semantics? With semantics on, a frame should cost what
//! changed in it, the rows at the edges of the window, whatever the page holds and whatever
//! stands beside it (ADR-0483).
//!
//! Run `cargo bench -p flui-widgets --bench scroll_frame`, and `-- <words>` for the pages whose
//! name holds them. It prints the median and the 99th percentile of a frame, in microseconds.

use std::time::{Duration, Instant};

use flui_testing::host::{HeadlessHost, HeadlessWindow};
use flui_widgets::ScrollController;

#[path = "support/scrolled_pages.rs"]
mod scrolled_pages;
use scrolled_pages::{Build, HEIGHT, PAGES, STEP, WIDTH};

const FRAME: Duration = Duration::from_millis(8);
const FRAMES: usize = 1_000;
/// Frames before the counted ones, which fill the page's buffers and caches.
const WARM_UP: usize = 50;

/// How long each of `frames` frames that scroll the page by [`STEP`] takes.
fn scrolled_frames(build: Build, semantics: bool, frames: usize) -> Vec<Duration> {
    let controller = ScrollController::new();
    let mut host = HeadlessHost::new(HeadlessWindow::new(WIDTH, HEIGHT));
    host.attach(&build(controller.clone()))
        .expect("a fresh window takes a root");
    if semantics {
        host.enable_semantics();
    }
    let _outcome = host.pump(FRAME);
    let mut times = Vec::with_capacity(frames);
    for frame in 0..WARM_UP + frames {
        // Down the page and back up, so that a short page never runs into its end.
        let step = frame % 800;
        let offset = 640.0 + step.min(800 - step) as f64 * STEP;
        let start = Instant::now();
        controller.jump_to(offset).expect("no build is running");
        let _outcome = host.pump(FRAME);
        if frame >= WARM_UP {
            times.push(start.elapsed());
        }
    }
    times
}

/// The median and the 99th percentile, in microseconds.
fn spread(mut times: Vec<Duration>) -> String {
    times.sort_unstable();
    let at = |percent: usize| times[(times.len() - 1) * percent / 100].as_secs_f64() * 1e6;
    format!("{:.0} / {:.0}", at(50), at(99))
}

fn main() {
    let test = std::env::args().any(|arg| arg == "--test");
    let wanted = std::env::args()
        .skip(1)
        .find(|arg| !arg.starts_with("--"))
        .unwrap_or_default();
    let frames = if test { 1 } else { FRAMES };
    println!(
        "{:<28}{:>16}{:>16}",
        "page", "semantics off", "semantics on"
    );
    for (name, build) in PAGES.into_iter().filter(|(name, _)| name.contains(&wanted)) {
        let [off, on] = [false, true].map(|on| spread(scrolled_frames(build, on, frames)));
        println!("{name:<28}{off:>16}{on:>16}");
    }
}
