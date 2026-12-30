//! One golden sheet of a catalog (ADR-0400 §6).
//!
//! `FLUI_SHEETS=<dir>` also writes each sheet there as a PNG, whatever the adapter.

use std::path::Path;
use std::time::Duration;

use flui::geometry::DevicePixelRatio;
use flui::testing::golden;
use flui::testing::scenario::{Find, HeldPointer, TestWindow, Tester, WindowSpec};
use flui::view::BoxedView;

/// How long a sheet runs before its frame is held: longer than any transition of the catalogs, and
/// the instant a repeating motion is held at.
pub const HELD_AT: Duration = Duration::from_millis(1_500);

/// Holds the application `app` makes in a window of `size` as the goldens `<name>_light` and
/// `<name>_dark`, after `hands` did to it what the sheet shows. `app` is told whether to be dark.
#[track_caller]
pub fn hold(
    name: &str,
    size: (u32, u32),
    app: impl Fn(bool) -> BoxedView,
    hands: impl Fn(&mut Tester),
) {
    let goldens = golden::goldens!();
    let two = DevicePixelRatio::try_new(2.0).expect("2 is a device pixel ratio");
    for (dark, theme) in [(false, "light"), (true, "dark")] {
        let name = format!("{name}_{theme}");
        let window = TestWindow::new(WindowSpec::new(size.0, size.1).scale(two));
        let mut t = Tester::mount_in(app(dark), window);
        hands(&mut t);
        let mut held = t.freeze_at(HELD_AT);
        if let (Some(dir), Some(renderer)) = (std::env::var_os("FLUI_SHEETS"), goldens.renderer()) {
            held.screenshot(renderer)
                .save_png(Path::new(&dir).join(format!("{name}.png")))
                .expect("the sheet is written");
        }
        held.golden(&goldens, &name);
    }
}

/// Rests a mouse over the control `find` finds.
pub fn hover(t: &mut Tester, find: &Find) {
    let at = t.rect(find).center();
    HeldPointer::mouse().move_to(t, at);
}
