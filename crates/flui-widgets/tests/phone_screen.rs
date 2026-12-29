//! `Fullscreen` and `HoldOrientation` ask for the window's screen for as long as
//! their child is shown.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::{ChangeNotifier, Listenable};
use flui_platform::ScreenOrientation::{Current, Landscape, Portrait};
use flui_platform::WindowMode;
use flui_testing::scenario::{TestWindow, Tester, WindowSpec};
use flui_widgets::prelude::*;
use flui_widgets::{AnimatedBuilder, ScreenOrientation};

/// A page whose content the test replaces.
struct Pages {
    t: Tester,
    changed: Rc<ChangeNotifier>,
    page: Rc<RefCell<BoxedView>>,
}

impl Pages {
    fn new(first: impl IntoView) -> Self {
        let changed = Rc::new(ChangeNotifier::new());
        let page = Rc::new(RefCell::new(first.into_view().boxed()));
        let given = Rc::clone(&page);
        let app = AnimatedBuilder::new(Rc::clone(&changed) as Rc<dyn Listenable>, move || {
            given.borrow().clone()
        });
        let mut t = Tester::mount_in(app, TestWindow::new(WindowSpec::new(64, 64)));
        t.pump();
        Self { t, changed, page }
    }

    fn show(&mut self, page: impl IntoView) {
        *self.page.borrow_mut() = page.into_view().boxed();
        self.changed.notify_listeners();
        self.t.pump();
        self.t.pump();
    }

    fn mode(&mut self) -> WindowMode {
        self.t.platform().window_mode()
    }

    fn held(&mut self) -> Option<ScreenOrientation> {
        self.t.platform().held_orientation()
    }

    /// The system puts the window in `mode`, and the application hears it.
    fn system(&mut self, mode: WindowMode) {
        self.t.platform().set_window_mode(mode);
        self.t.pump();
    }
}

fn film() -> Fullscreen {
    Fullscreen::new(SizedBox::shrink())
}

/// The window is fullscreen while the widget is enabled and in front, and has its
/// mode again afterwards, by whichever way the page went.
#[test]
fn a_film_has_the_window_fullscreen_while_it_is_shown() {
    let mut pages = Pages::new(film().enabled(false));
    assert_eq!(pages.mode(), WindowMode::Normal);
    pages.show(film());
    assert_eq!(pages.mode(), WindowMode::Fullscreen);
    pages.show(film().enabled(false));
    assert_eq!(pages.mode(), WindowMode::Normal, "not enabled");
    pages.show(film());
    pages.show(SizedBox::shrink());
    assert_eq!(pages.mode(), WindowMode::Normal, "gone");

    pages.system(WindowMode::Maximized);
    let tabs = |index| {
        IndexedStack::new(vec![film().boxed(), SizedBox::shrink().boxed()]).index(Some(index))
    };
    pages.show(tabs(0));
    assert_eq!(pages.mode(), WindowMode::Fullscreen);
    pages.show(tabs(1));
    assert_eq!(pages.mode(), WindowMode::Maximized, "behind another tab");
    pages.show(tabs(0));
    assert_eq!(pages.mode(), WindowMode::Fullscreen);
    pages.t.finish();
}

/// The user's leaving is told once, to the callback the widget has then, and the
/// window is not taken back until the widget is enabled anew. What the widget does
/// itself is not told.
#[test]
fn a_film_hears_that_the_user_left() {
    let left = Rc::new(Cell::new((0, 0)));
    let told = |enabled, by: (u32, u32)| {
        let left = Rc::clone(&left);
        film().enabled(enabled).on_leave(move |_| {
            let (old, new) = left.get();
            left.set((old + by.0, new + by.1));
        })
    };
    let mut pages = Pages::new(told(true, (1, 0)));
    pages.show(told(true, (0, 1)));
    pages.system(WindowMode::Normal);
    assert_eq!(left.get(), (0, 1));
    pages.system(WindowMode::Maximized);
    assert_eq!(left.get(), (0, 1), "it left once");
    pages.show(told(true, (0, 1)));
    assert_eq!(pages.mode(), WindowMode::Maximized, "as the user left it");

    pages.show(told(false, (0, 1)));
    pages.show(told(true, (0, 1)));
    assert_eq!(pages.mode(), WindowMode::Fullscreen, "enabled anew");
    pages.system(WindowMode::Normal);
    assert_eq!(left.get(), (0, 2), "and heard again");
    pages.show(told(false, (0, 1)));
    pages.show(told(true, (0, 1)));
    pages.show(told(false, (0, 1)));
    assert_eq!(left.get(), (0, 2), "the widget left by itself");
    pages.t.finish();
}

/// A film the user took out of fullscreen stays so behind another page and in
/// front again, until it is enabled anew.
#[test]
fn a_film_the_user_left_does_not_enter_as_it_is_uncovered() {
    let tabs = |film: Fullscreen, index| {
        IndexedStack::new(vec![film.boxed(), SizedBox::shrink().boxed()]).index(Some(index))
    };
    let mut pages = Pages::new(tabs(film(), 0));
    assert_eq!(pages.mode(), WindowMode::Fullscreen);
    pages.system(WindowMode::Normal);
    for index in [1, 0] {
        pages.show(tabs(film(), index));
        assert_eq!(pages.mode(), WindowMode::Normal, "tab {index}");
    }
    pages.show(tabs(film().enabled(false), 0));
    pages.show(tabs(film(), 0));
    assert_eq!(pages.mode(), WindowMode::Fullscreen, "enabled anew");

    let two_films =
        |index| IndexedStack::new(vec![film().boxed(), film().boxed()]).index(Some(index));
    pages.show(SizedBox::shrink());
    pages.show(two_films(0));
    pages.system(WindowMode::Normal);
    pages.show(two_films(1));
    assert_eq!(
        pages.mode(),
        WindowMode::Fullscreen,
        "the other film enters"
    );
    pages.show(two_films(0));
    assert_eq!(pages.mode(), WindowMode::Normal, "as the user left it");
    pages.t.finish();
}

/// Of the widgets shown the newest decides, also after an older one asked for
/// something else; one that is hidden or asks for nothing holds nothing.
#[test]
fn the_page_in_front_decides_the_orientation() {
    let page = |app: Option<ScreenOrientation>, film: Option<ScreenOrientation>| {
        let film = film.map_or_else(
            || SizedBox::shrink().boxed(),
            |film| HoldOrientation::new(film, SizedBox::shrink()).boxed(),
        );
        HoldOrientation::new(app, film)
    };
    let mut pages = Pages::new(page(Some(Portrait), None));
    assert_eq!(pages.held(), Some(Portrait));
    pages.show(page(Some(Portrait), Some(Landscape)));
    assert_eq!(pages.held(), Some(Landscape));
    pages.show(page(Some(Current), Some(Landscape)));
    assert_eq!(pages.held(), Some(Landscape), "the film is newer");
    pages.show(page(Some(Current), None));
    assert_eq!(pages.held(), Some(Portrait), "as the page had it");
    pages.show(page(None, None));
    assert_eq!(pages.held(), None);

    let tabs = |index| {
        let film = HoldOrientation::new(Landscape, SizedBox::shrink()).boxed();
        IndexedStack::new(vec![film, SizedBox::shrink().boxed()]).index(Some(index))
    };
    for (index, held) in [(0, Some(Landscape)), (1, None), (0, Some(Landscape))] {
        pages.show(tabs(index));
        assert_eq!(pages.held(), held, "tab {index}");
    }
    pages.show(SizedBox::shrink());
    assert_eq!(pages.held(), None);
    pages.t.finish();
}

/// A game that keeps the screen as it is, behind a film that turned it, has it
/// the way up it had once it is in front again.
#[test]
fn a_game_behind_a_film_is_not_locked_the_way_the_film_left_it() {
    let tabs = |index| {
        let hold = |orientation| HoldOrientation::new(orientation, SizedBox::shrink()).boxed();
        IndexedStack::new(vec![hold(Current), hold(Landscape)]).index(Some(index))
    };
    let mut pages = Pages::new(tabs(0));
    assert_eq!(pages.held(), Some(Current));
    pages.show(tabs(1));
    assert_eq!(pages.held(), Some(Landscape));
    pages.t.resize(96, 64, std::num::NonZeroU32::MIN);
    pages.show(tabs(0));
    assert_eq!(pages.held(), Some(Portrait), "its window was not wide");
    pages.show(tabs(0));
    assert_eq!(pages.held(), Some(Portrait), "built again");
    pages.show(SizedBox::shrink());
    assert_eq!(pages.held(), None);
    pages.t.finish();
}
