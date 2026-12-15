//! Each screen settles and holds its golden, the picture the README links.
//!
//! `FLUI_SHOWCASE_SHOTS=<dir>` also writes each frame there as a PNG, whatever the adapter, to
//! look at a change before its golden is taken.

use flui::geometry::DevicePixelRatio;
use flui::prelude::*;
use flui::testing::golden::{self, Held};
use flui::testing::scenario::{TestWindow, Tester, WindowSpec};
use flui_showcase::{ScreenSize, home, pulse, trips};

/// Settles `view` in a window of `size` at two device pixels per logical pixel, writes it to
/// `FLUI_SHOWCASE_SHOTS` when that is set, and holds it as the golden `name`.
fn hold(view: impl IntoView, size: ScreenSize, name: &str) {
    let two = DevicePixelRatio::try_new(2.0).expect("2 is a device pixel ratio");
    let window = TestWindow::new(WindowSpec::new(size.width, size.height).scale(two));
    let goldens = golden::goldens!();
    let mut t = Tester::mount_in(view, window);
    let mut settled = t.settle();
    if let (Some(dir), Some(renderer)) =
        (std::env::var_os("FLUI_SHOWCASE_SHOTS"), goldens.renderer())
    {
        let path = std::path::Path::new(&dir).join(format!("{name}.png"));
        settled
            .screenshot(renderer)
            .save_png(&path)
            .expect("the shot is written");
    }
    let held = settled.golden(&goldens, name);
    if std::env::var_os("FLUI_REQUIRE_GOLDENS").is_some()
        && std::env::var_os("FLUI_BLESS").is_none()
    {
        assert_eq!(held, Held::Matches, "the run requires a verified golden");
    }
}

#[test]
fn pulse_holds_its_golden() {
    hold(pulse::Pulse, pulse::SIZE, "pulse");
}

#[test]
fn trips_holds_its_golden() {
    hold(trips::Trips, trips::SIZE, "trips");
}

#[test]
fn home_holds_its_golden() {
    hold(home::Home, home::SIZE, "home");
}
