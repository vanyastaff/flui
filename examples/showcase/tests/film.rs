//! The hero, operated: the week switches, a swipe turns the carousel, the lights go out and come
//! back, and the hero ends as it began, so the README's film of it loops.
//!
//! `FLUI_SHOWCASE_FILM=<dir>` also writes every second frame there as a PNG, the pictures of
//! `examples/showcase/hero.webp` (docs/testing.md, "Engine goldens").

use std::path::PathBuf;
use std::time::Duration;

use flui::geometry::DevicePixelRatio;
use flui::testing::golden::{self, Goldens};
use flui::testing::scenario::{
    Find, HeldPointer, Matcher, TestWindow, Tester, WindowSpec, find, matcher,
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
        Self {
            t: Tester::mount_in(hero::Hero, TestWindow::new(window)),
            finger: HeldPointer::touch(),
            goldens: golden::goldens!(),
            pictures: std::env::var_os("FLUI_SHOWCASE_FILM").map(PathBuf::from),
            taken: 0,
        }
    }

    /// Lets the application run for `pictures` pictures.
    fn roll(&mut self, pictures: usize) {
        for _ in 0..pictures {
            let frame = self.t.freeze_at(PICTURE);
            if let (Some(dir), Some(renderer)) = (&self.pictures, self.goldens.renderer()) {
                let path = dir.join(format!("{:04}.png", self.taken));
                let picture = frame.screenshot(renderer);
                picture.save_png(path).expect("the picture is written");
            }
            self.taken += 1;
        }
    }

    /// The pixels the hero shows now, where there is a renderer to draw them.
    fn still(&mut self) -> Option<Vec<u8>> {
        let frame = self.t.settle();
        let renderer = self.goldens.renderer()?;
        Some(frame.screenshot(renderer).rgba().to_vec())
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

#[test]
fn the_hero_works_and_ends_as_it_began() {
    let mut film = Film::of_the_hero();
    let lights = Find::from_locator(Locator::role(Role::CheckBox).name("Ceiling lights"));
    let first = film.still();
    film.roll(18);
    film.shows("48 210", matcher::visible());

    film.tap(&find::button("Last week"));
    film.shows("59 460", matcher::visible());
    film.shows("Long run", matcher::visible());

    film.turn_carousel("Dolomites", -110.0);
    film.tap(&lights);
    film.roll(10);
    film.tap(&lights);

    film.turn_carousel("Lofoten", 110.0);
    film.tap(&find::button("This week"));
    film.shows("48 210", matcher::visible());
    film.shows("Morning run", matcher::visible());
    film.roll(14);
    assert!(film.still() == first, "the last picture is the first one");
    film.t.finish();
}
