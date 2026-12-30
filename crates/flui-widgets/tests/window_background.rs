//! `WindowBackground` hands its colour to the window it is presented in
//! (ADR-0469 §1), through a tester: the window's frames clear to the
//! colour it was first given, to each new colour, and keep the window's
//! colour when it is given none.

use std::cell::Cell;
use std::rc::Rc;

use flui_foundation::ChangeNotifier;
use flui_layer::SceneBackground;
use flui_painting::styling::{Color, OpaqueColor};
use flui_testing::scenario::{TestWindow, Tester, WindowSpec};
use flui_widgets::__private::WindowBackground;
use flui_widgets::prelude::*;
use flui_widgets::{AnimatedBuilder, SizedBox};

/// The colour a view was first given is the window's from the first frame;
/// a new colour is the next frame's, and none leaves the window's colour as
/// it is.
///
/// Red-check: drop `init_state`'s apply and the first frame clears to white;
/// drop the apply in `did_update_view` and the second colour never reaches
/// the window.
/// ```diff
/// src/app/window_background.rs
/// -        self.apply(self.first);
/// ```
/// ```diff
/// src/app/window_background.rs
/// -            self.apply(new.color);
/// ```
#[test]
fn a_window_clears_to_the_colour_its_view_hands_it() {
    let dark = OpaqueColor::try_new(Color::rgb(0x1C, 0x1B, 0x1F)).expect("opaque");
    let color = Rc::new(Cell::new(Some(dark)));
    let changed = Rc::new(ChangeNotifier::new());
    let given = Rc::clone(&color);
    let app = AnimatedBuilder::new(
        Rc::clone(&changed) as Rc<dyn flui_foundation::Listenable>,
        move || WindowBackground::new(given.get(), SizedBox::shrink()).boxed(),
    );
    let mut t = Tester::mount_in(app, TestWindow::new(WindowSpec::new(64, 64)));
    assert_eq!(
        t.frame().background(),
        Some(SceneBackground::Opaque(dark)),
        "the first frame clears to the colour the view was given"
    );

    color.set(Some(OpaqueColor::BLACK));
    changed.notify_listeners();
    t.pump();
    assert_eq!(
        t.frame().background(),
        Some(SceneBackground::Opaque(OpaqueColor::BLACK))
    );

    color.set(None);
    changed.notify_listeners();
    t.pump();
    assert_eq!(
        t.frame().background(),
        Some(SceneBackground::Opaque(OpaqueColor::BLACK)),
        "a view given no colour leaves the window's"
    );
    t.finish();
}
