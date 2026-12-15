//! Each screen settles and holds its golden, the picture the README links.
//!
//! `FLUI_SHOWCASE_SHOTS=<dir>` also writes each frame there as a PNG, whatever the adapter, to
//! look at a change before its golden is taken.

use flui::geometry::DevicePixelRatio;
use flui::prelude::*;
use flui::testing::golden::{self, Held};
use flui::testing::scenario::{TestWindow, Tester, WindowSpec};
use flui_showcase::{ScreenSize, hero, home, pulse, trips};

/// Settles `view` in a window of `size` at `scale` device pixels per logical pixel, writes it to
/// `FLUI_SHOWCASE_SHOTS` when that is set, and holds it as the golden `name`.
fn hold(view: impl IntoView, size: ScreenSize, scale: f64, name: &str) {
    let scale = DevicePixelRatio::try_new(scale).expect("a device pixel ratio");
    let window = TestWindow::new(WindowSpec::new(size.width, size.height).scale(scale));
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
    hold(pulse::Pulse, pulse::SIZE, 2.0, "pulse");
}

#[test]
fn trips_holds_its_golden() {
    hold(trips::Trips, trips::SIZE, 2.0, "trips");
}

#[test]
fn home_holds_its_golden() {
    hold(home::Home, home::SIZE, 2.0, "home");
}

#[test]
fn the_hero_holds_its_golden() {
    hold(hero::Hero, hero::SIZE, 1.5, "hero");
}
