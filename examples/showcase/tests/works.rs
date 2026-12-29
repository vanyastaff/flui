//! The screens do what they show: each control moves the state behind it.

use flui::prelude::*;
use flui::testing::scenario::{Find, TestWindow, Tester, WindowSpec, find, matcher};
use flui::testing::{Locator, Role};
use flui_showcase::ScreenSize;
use flui_showcase::home::{self, Home};
use flui_showcase::pulse::{self, Pulse};

fn open(screen: impl IntoView, size: ScreenSize) -> Tester {
    Tester::mount_in(
        screen,
        TestWindow::new(WindowSpec::new(size.width, size.height)),
    )
}

#[test]
fn last_week_shows_its_own_workouts() {
    let mut t = open(Pulse, pulse::SIZE);
    t.expect(&find::text("48 210"), matcher::visible());

    t.tap(&find::button("Last week"));

    t.expect(&find::text("59 460"), matcher::visible());
    t.expect(&find::text("Long run"), matcher::visible());
    t.expect(&find::text("Morning run"), matcher::gone());
    t.finish();
}

#[test]
fn a_row_switches_only_what_it_names() {
    let switch = |name: &str| Find::from_locator(Locator::role(Role::CheckBox).name(name));
    let (lights, speaker) = (switch("Ceiling lights"), switch("Speaker"));
    let mut t = open(Home, home::SIZE);
    let on = t.read(&lights).checked;
    assert_eq!(t.read(&speaker).checked, on);

    t.tap(&lights);
    assert_ne!(t.read(&lights).checked, on, "the lights are out");
    assert_eq!(t.read(&speaker).checked, on, "the speaker still plays");

    t.tap(&lights);
    t.expect(&lights, matcher::checked());

    for key in ["Enter", " "] {
        let before = t.read(&lights).checked;
        t.press_keys_on(&lights, &[key]);
        assert_ne!(t.read(&lights).checked, before, "{key:?} switches it");
    }
    t.finish();
}
