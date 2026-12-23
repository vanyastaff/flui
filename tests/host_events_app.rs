//! The host events application (`tests/fixtures/host_events_app/`) headless: the lines the live
//! device scenario of `flui-cli` reads say what the host did, so a device that shows another line
//! differs in its host.

use flui::platform::SystemNotice;
use flui::testing::scenario::matcher::exists;
use flui::testing::scenario::{Headless, Tester, find};

#[path = "fixtures/host_events_app/app.rs"]
mod app;

/// The device scenario starts the application by this call, which a phone's build is a slow place
/// to find refused by the compiler.
const _: fn() -> Result<(), flui::LaunchError> = app::run;

fn launched() -> Tester<Headless> {
    let mut t = Tester::mount(app::host_events_app());
    t.pump();
    t
}

#[test]
fn a_copy_is_pasted_back() {
    let mut t = launched();
    t.expect(&find::text("clipboard: not read"), exists());
    t.tap(&find::button("Copy"));
    t.expect(&find::text("clipboard: written"), exists());
    t.tap(&find::button("Paste"));
    t.expect(
        &find::text(format!("clipboard: pasted {}", app::COPIED)),
        exists(),
    );
    t.finish();
}

#[test]
fn a_press_and_a_key_name_what_made_them() {
    let mut t = launched();
    t.tap(&find::text("Press here"));
    t.expect(&find::text("presses: Mouse"), exists());
    t.press_keys(&["k"]);
    t.expect(&find::text("key: k"), exists());
    t.finish();
}

#[test]
fn a_trip_to_the_background_and_a_notice_are_journalled() {
    let mut t = launched();
    t.expect(&find::text("states: Resumed"), exists());
    t.platform()
        .set_window_focused(false)
        .set_window_visible(false)
        .set_window_visible(true)
        .set_window_focused(true)
        .notify(SystemNotice::SessionLocked);
    t.pump();
    t.expect(
        &find::text("states: Resumed, Inactive, Hidden, Inactive, Resumed"),
        exists(),
    );
    t.expect(&find::text("notices: SessionLocked"), exists());
    t.finish();
}
