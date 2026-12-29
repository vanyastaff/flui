//! The hero, operated: the week switches, a swipe turns the carousel, the lights go out and come
//! back, and the hero ends as it began, so the README's film of it loops.
//!
//! `FLUI_SHOWCASE_FILM=<dir>` also writes every second frame there as a PNG, the pictures of
//! `examples/showcase/hero.webp` (docs/testing.md, "Engine goldens").

use std::path::{Path, PathBuf};
use std::time::Duration;

use flui::geometry::DevicePixelRatio;
use flui::testing::golden::{self, Goldens, Screenshot};
use flui::testing::scenario::{
    AuditRule, Find, HeldPointer, Matcher, TestWindow, Tester, WindowSpec, find, matcher,
};
use flui::testing::{Locator, Role};
use flui_showcase::hero;

/// Two frames of a 60 Hz display between two pictures of the film.
const PICTURE: Duration = Duration::from_micros(33_333);

/// The hero under the finger that operates it, filmed when a directory is named.
struct Film {
    t: Tester,
    finger: HeldPointer,
    goldens: Goldens,
    pictures: Option<PathBuf>,
    taken: usize,
}

impl Film {
    fn of_the_hero() -> Self {
        let scale = DevicePixelRatio::try_new(1.5).expect("a device pixel ratio");
        let window = WindowSpec::new(hero::SIZE.width, hero::SIZE.height).scale(scale);
        let goldens = golden::goldens!();
        let pictures = std::env::var_os("FLUI_SHOWCASE_FILM").map(PathBuf::from);
        let must_draw = pictures.is_some() || std::env::var_os("FLUI_REQUIRE_GOLDENS").is_some();
        assert!(
            goldens.renderer().is_some() || !must_draw,
            "the run asks for the pictures, and no renderer draws them"
        );
        Self {
            t: Tester::mount_in(hero::Hero, TestWindow::new(window)),
            finger: HeldPointer::touch(),
            goldens,
            pictures,
            taken: 0,
        }
    }

    /// Lets the application run for `pictures` pictures.
    fn roll(&mut self, pictures: usize) {
        for _ in 0..pictures {
            let frame = self.t.freeze_at(PICTURE);
            if let (Some(dir), Some(renderer)) = (&self.pictures, self.goldens.renderer()) {
                write(dir, self.taken, &frame.screenshot(renderer));
            }
            self.taken += 1;
        }
    }

    /// Takes the next picture as [`Self::roll`] does and returns its pixels, where there is a
    /// renderer to draw them. An animation still running is in them half way.
    fn picture(&mut self) -> Option<Vec<u8>> {
        let frame = self.t.freeze_at(PICTURE);
        let number = self.taken;
        self.taken += 1;
        let picture = frame.screenshot(self.goldens.renderer()?);
        if let Some(dir) = &self.pictures {
            write(dir, number, &picture);
        }
        Some(picture.rgba().to_vec())
    }

    /// Taps `control` and lets what it started end.
    fn tap(&mut self, control: &Find) {
        let at = self.t.rect(control).center();
        self.finger.press(&mut self.t, at);
        self.roll(4);
        self.finger.release(&mut self.t);
        self.roll(30);
    }

    /// Drags the carousel by `dx`, a step a picture, and lets it settle.
    fn turn_carousel(&mut self, from: &str, dx: f64) {
        const STEPS: usize = 12;
        let mut at = self.t.rect(&find::text(from)).center();
        self.finger.press(&mut self.t, at);
        self.roll(2);
        for step in 0..STEPS {
            // The finger speeds up and slows down along a sine.
            let share = |step: usize| {
                let turn = std::f64::consts::PI * f64::from(step as u8) / f64::from(STEPS as u8);
                (1.0 - turn.cos()) / 2.0
            };
            at.x += dx * (share(step + 1) - share(step));
            self.finger.move_to(&mut self.t, at);
            self.roll(1);
        }
        self.finger.release(&mut self.t);
        self.roll(24);
    }

    fn shows(&mut self, text: &str, matcher: Matcher) {
        self.t.expect(&find::text(text), matcher);
    }
}

/// Writes the film's picture `number` into `dir`.
fn write(dir: &Path, number: usize, picture: &Screenshot) {
    let path = dir.join(format!("{number:04}.png"));
    picture.save_png(path).expect("the picture is written");
}

#[test]
fn the_hero_works_and_ends_as_it_began() {
    let mut film = Film::of_the_hero();
    let lights = Find::from_locator(Locator::role(Role::CheckBox).name("Ceiling lights"));
    let lofoten = find::text("Lofoten");
    let first = film.picture();
    film.roll(17);
    film.shows("48 210", matcher::visible());

    film.tap(&find::button("Last week"));
    film.shows("59 460", matcher::visible());
    film.shows("Long run", matcher::visible());

    let before = film.t.rect(&lofoten).x;
    film.turn_carousel("Dolomites", -110.0);
    let turned = film.t.rect(&lofoten).x;
    assert!(
        turned < before - 50.0,
        "the swipe moves the card: {before} to {turned}"
    );

    film.t.expect(&lights, matcher::checked());
    let on = film.t.read(&lights).checked;
    film.tap(&lights);
    assert_ne!(film.t.read(&lights).checked, on, "the lights are out");
    film.roll(10);
    film.tap(&lights);
    film.t.expect(&lights, matcher::checked());

    film.turn_carousel("Lofoten", 110.0);
    let back = film.t.rect(&lofoten).x;
    assert!(
        (back - before).abs() < 0.5,
        "the card is back: {before} to {back}"
    );

    film.tap(&find::button("This week"));
    film.roll(13);
    // Taken before anything is expected: an expectation lets the clock run until it holds, and
    // would end an animation that the film cuts.
    assert!(film.picture() == first, "the last picture is the first one");
    film.shows("48 210", matcher::visible());
    film.shows("Morning run", matcher::visible());
    film.t.expect_finding(
        AuditRule::ContentOverflow,
        "the label of Play everywhere has 18 px for its 20.4 (issue 4907)",
    );
    film.t.finish();
}
