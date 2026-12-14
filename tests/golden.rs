//! `Settled::golden` and `Settled::screenshot` draw the frame a tester holds with the engine's
//! headless renderer, in device pixels, and hold it exactly against its reference on the
//! adapter `tests/goldens/goldens.toml` names (ADR-0400 §6).

use flui::prelude::*;
use flui::testing::golden;
use flui::testing::scenario::{TestWindow, Tester, WindowSpec};
use flui_foundation::geometry::DevicePixelRatio;

/// A card on a tinted ground with a line of text: shapes, colour and glyphs in one frame.
fn card() -> impl IntoView {
    Container::new().color(Color::rgb(236, 239, 244)).child(
        Center::new().child(
            Container::new()
                .width(120.0)
                .height(56.0)
                .color(Color::rgb(0, 106, 106))
                .child(Center::new().child(Text::new("FLUI"))),
        ),
    )
}

/// A 160 x 100 window at two device pixels per logical pixel.
fn window() -> TestWindow {
    let two = DevicePixelRatio::try_new(2.0).expect("2 is a device pixel ratio");
    TestWindow::new(WindowSpec::new(160, 100).scale(two))
}

#[test]
fn a_held_frame_is_drawn_in_device_pixels_and_the_same_bytes_twice() {
    let Ok(renderer) = golden::renderer() else {
        eprintln!("skipping: no usable GPU");
        return;
    };
    let mut t = Tester::mount_in(card(), window());
    let settled = t.settle();
    let first = settled.screenshot(renderer.as_ref());
    let second = settled.screenshot(renderer.as_ref());
    assert_eq!((first.width(), first.height()), (320, 200));
    assert!(first == second, "two draws of one held frame differ");

    let pixel = |x: u32, y: u32| {
        let at = usize::try_from((y * first.width() + x) * 4).expect("the frame fits usize");
        <[u8; 4]>::try_from(&first.rgba()[at..at + 4]).expect("four channels")
    };
    assert_eq!(pixel(4, 4), [236, 239, 244, 255], "the ground");
    assert_eq!(pixel(110, 60), [0, 106, 106, 255], "the card");
}

#[test]
fn a_held_frame_holds_its_golden() {
    let goldens = golden::goldens!();
    let mut t = Tester::mount_in(card(), window());
    t.settle().golden(&goldens, "facade_card");
}
