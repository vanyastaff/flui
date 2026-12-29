//! The viewer's loop, played with no window.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use flui_embed::NextTurn;
use flui_foundation::geometry::{Offset, Size};
use host_loop::{Canvas, Gpu, PICTURE, Step, Viewer};
use web_time::Instant;

const SIZE: Size<i32> = Size::new(480, 300);

/// The viewer, the picture it draws into and its time.
struct Played {
    viewer: Viewer,
    canvas: Canvas,
    now: Instant,
    woken: Arc<AtomicUsize>,
}

impl Played {
    /// `None` where nothing draws: the test is skipped then, except in CI, which sets
    /// `FLUI_REQUIRE_GPU`.
    fn start() -> Option<Self> {
        let gpu = Gpu::try_new().ok();
        assert!(
            gpu.is_some() || std::env::var_os("FLUI_REQUIRE_GPU").is_none(),
            "no GPU here"
        );
        let now = Instant::now();
        let woken = Arc::new(AtomicUsize::new(0));
        let wakes = Arc::clone(&woken);
        let viewer = Viewer::try_new(gpu?, SIZE, now, move || {
            wakes.fetch_add(1, Ordering::SeqCst);
        })
        .expect("a viewer");
        let canvas = Canvas::new(viewer.gpu(), SIZE);
        Some(Self {
            viewer,
            canvas,
            now,
            woken,
        })
    }

    fn step(&mut self) -> Step {
        self.now += PICTURE;
        (self.viewer.step(self.now, &self.canvas.view)).expect("the device stands")
    }

    fn click(&mut self) {
        for down in [true, false] {
            self.viewer.press(down, Offset::new(97.0, 65.0), self.now);
        }
    }

    /// Steps until the loop may sleep, and says how many steps drew.
    fn rest(&mut self) -> usize {
        let mut drew = 0;
        for _ in 0..120 {
            let step = self.step();
            drew += usize::from(step.drew);
            if step.next == NextTurn::WhenWoken {
                return drew;
            }
        }
        panic!("the loop never came to rest");
    }

    fn pixels(&self) -> Vec<u8> {
        self.canvas.pixels(self.viewer.gpu())
    }
}

/// The pixel at (`x`, `y`) of a picture of [`SIZE`].
fn at(pixels: &[u8], x: usize, y: usize) -> [u8; 4] {
    let start = (y * 480 + x) * 4;
    std::array::from_fn(|channel| pixels[start + channel])
}

/// The cube turns behind the interface, whose button stops it: the loop then sleeps.
#[test]
fn the_button_stops_the_cube_and_the_loop_sleeps() {
    let Some(mut played) = Played::start() else {
        return;
    };
    let first = played.step();
    assert_eq!((first.drew, first.next), (true, NextTurn::Now));
    let before = played.pixels();
    let ground = at(&before, 470, 290);
    assert_ne!(at(&before, 240, 150), ground, "the cube");
    assert_ne!(
        at(&before, 8, 8),
        ground,
        "the card of the interface over it"
    );
    for _ in 0..10 {
        assert!(played.step().drew);
    }
    let after = played.pixels();
    assert_ne!(before, after, "it turned");
    assert_eq!(at(&before, 8, 8), at(&after, 8, 8));

    played.click();
    played.rest();
    let stopped = played.pixels();
    let step = played.step();
    assert_eq!((step.drew, step.next), (false, NextTurn::WhenWoken));
    assert_eq!(played.pixels(), stopped);

    played.click();
    assert!(played.step().drew);
    assert_eq!(played.step().next, NextTurn::Now, "it turns again");
}

/// A covered window draws nothing and wakes nobody, and shows the scene again once it is not.
#[test]
fn a_covered_viewer_lets_its_loop_sleep() {
    let Some(mut played) = Played::start() else {
        return;
    };
    played.step();
    played.viewer.set_covered(true);
    assert_eq!(played.rest(), 0);
    played.woken.store(0, Ordering::SeqCst);
    for _ in 0..10 {
        let step = played.step();
        assert_eq!((step.drew, step.next), (false, NextTurn::WhenWoken));
    }
    assert_eq!(played.woken.load(Ordering::SeqCst), 0);

    played.viewer.set_covered(false);
    assert!(played.step().drew);
}

/// The scene and the interface are drawn again on the device that follows a lost one.
#[test]
fn a_replaced_device_shows_the_same_picture() {
    let Some(mut played) = Played::start() else {
        return;
    };
    played.step();
    played.click();
    played.rest();
    let before = played.pixels();

    played.viewer.gpu().device.destroy();
    let next = Gpu::try_new().expect("another device");
    (played.viewer.replace_device(next)).expect("it is drawn on");
    played.canvas = Canvas::new(played.viewer.gpu(), SIZE);
    assert!(played.rest() > 0);
    assert_eq!(played.pixels(), before);
}
