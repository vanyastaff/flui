//! `StillFrame::golden` and `StillFrame::screenshot` draw the frame a tester holds with the engine's
//! headless renderer, in device pixels, and hold it exactly against its reference on the
//! adapter `tests/goldens/goldens.toml` names (ADR-0400 §6). A host without a usable GPU skips
//! both, and fails them where the run requires goldens (`FLUI_REQUIRE_GOLDENS`, as CI's
//! goldens step sets it).

use flui::prelude::*;
use flui::testing::frame::{CapturedRenderer, Seam};
use flui::testing::golden::{self, GoldenMatch};
use flui::testing::{TestError, TestWindow, Tester, WindowSpec};
use flui_foundation::geometry::DevicePixelRatio;

mod crossing_planes_readback;
#[cfg(feature = "cupertino")]
mod cupertino_sheets;
#[cfg(feature = "material")]
mod material_sheets;
#[cfg(any(feature = "cupertino", feature = "material"))]
mod sheet;

/// Whether the run requires every golden to be verified.
fn required() -> bool {
    std::env::var_os("FLUI_REQUIRE_GOLDENS").is_some()
}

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

/// [`card`] with another ground and text.
fn changed_card() -> impl IntoView {
    Container::new()
        .color(Color::rgb(32, 36, 44))
        .child(Center::new().child(Text::new("drawn")))
}

/// A 160 x 100 window at two device pixels per logical pixel.
fn window() -> TestWindow {
    let two = DevicePixelRatio::try_new(2.0).expect("2 is a device pixel ratio");
    TestWindow::new(WindowSpec::new(160, 100).scale(two))
}

#[test]
fn a_held_frame_is_drawn_in_device_pixels_and_the_same_bytes_twice() {
    let goldens = golden::goldens!();
    let Some(renderer) = goldens.renderer() else {
        assert!(
            !required(),
            "the run requires goldens and no renderer could be made"
        );
        eprintln!("skipping: no usable GPU");
        return;
    };
    let mut t = Tester::mount_in(card(), window());
    let still_frame = t.settle();
    let first = still_frame.screenshot(renderer);
    let second = still_frame.screenshot(renderer);
    assert_eq!((first.width(), first.height()), (320, 200));
    assert!(first == second, "two draws of one held frame differ");

    let pixel = |x: u32, y: u32| {
        let at = usize::try_from((y * first.width() + x) * 4).expect("the frame fits usize");
        <[u8; 4]>::try_from(&first.rgba()[at..at + 4]).expect("four channels")
    };
    // Left of the card (device x 40..280, y 44..156) and inside it, beside the text.
    assert_eq!(pixel(20, 100), [236, 239, 244, 255], "the ground");
    assert_eq!(pixel(60, 100), [0, 106, 106, 255], "the card");
    assert_eq!(
        pixel(160, 20),
        [236, 239, 244, 255],
        "the ground above the card"
    );

    let dir = tempfile::tempdir().expect("scratch directory");
    let path = dir.path().join("card.png");
    first.save_png(&path).expect("the screenshot is written");
    assert!(
        std::fs::metadata(&path).is_ok_and(|file| file.len() > 0),
        "the PNG is written"
    );
}

#[test]
fn a_held_frame_holds_its_golden() {
    let goldens = golden::goldens!();
    let mut t = Tester::mount_in(card(), window());
    let golden_match = t.settle().golden(&goldens, "facade_card");
    if required() && std::env::var_os("FLUI_BLESS").is_none() {
        assert_eq!(
            golden_match,
            GoldenMatch::Matches,
            "the run requires a verified golden"
        );
    }
}

#[test]
fn a_golden_name_is_refused_before_the_frame_is_drawn() {
    let goldens = golden::goldens!();
    let mut t = Tester::mount_in(card(), window());
    let refused = t.settle().try_golden(&goldens, "Card-1");
    // The check that runs before the renderer says the name alone; a refusal after the frame
    // was drawn, or of a host with no renderer, opens with the name and a colon.
    let Err(TestError::Golden { reason, .. }) = &refused else {
        panic!("an upper-case name with a dash is refused as a golden failure: {refused:?}");
    };
    assert!(reason.starts_with("the golden name \"Card-1\""), "{reason}");
}

/// A window drawn by the engine keeps the image its last frame leaves: over frames that change
/// shapes, colours and glyphs it is the scene drawn whole by a renderer that kept nothing.
/// Each frame's report carries what the engine did for it.
#[test]
fn a_window_drawn_by_the_engine_keeps_its_scene_drawn_whole() {
    let renderer = match golden::window_renderer() {
        Ok(renderer) => renderer,
        Err(error) => {
            assert!(!required(), "the run requires a renderer: {error}");
            eprintln!("skipping: no usable GPU ({error})");
            return;
        }
    };
    let mut t = Tester::mount_in(card(), window().drawn_by(renderer));
    let first = t.frame().capture();
    assert!(
        matches!(first.taken_on().renderer, CapturedRenderer::Drew(_)),
        "{:?}",
        first.taken_on().renderer
    );
    assert_eq!(t.recompute().held.last(), Some(&Seam::Pixels));

    t.replace_root(changed_card());
    drop(t.settle());
    let second = t.frame().capture();
    let recorded = second.record(Seam::Raster).expect("the scene is recorded");
    assert!(recorded.contains("Glyph x"), "{recorded}");
    assert_ne!(Some(recorded), first.record(Seam::Raster));
    let record = second.record(Seam::Pixels).expect("the window is drawn");
    assert_eq!(record.lines().next(), Some("320 by 200"));
    assert_ne!(Some(record), first.record(Seam::Pixels));
    assert_eq!(t.recompute().held.last(), Some(&Seam::Pixels));

    t.replace_root(card());
    let raster = t.frame().report().raster;
    let raster = raster.expect("a frame of the engine is counted");
    assert_ne!(raster.nodes_entered, 0);
}
