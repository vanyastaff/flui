//! `WindowBackground` hands its colour to the window it is presented in
//! (ADR-0469 §1), through a headless host: the window's frames clear to the
//! colour it was first given, to each new colour, and keep the window's
//! colour when it is given none.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::ChangeNotifier;
use flui_layer::SceneBackground;
use flui_painting::styling::{Color, OpaqueColor};
use flui_testing::host::{HeadlessHost, HeadlessWindow};
use flui_widgets::__private::WindowBackground;
use flui_widgets::prelude::*;
use flui_widgets::{AnimatedBuilder, SizedBox};

const FRAME: Duration = Duration::from_millis(16);

fn background(host: &HeadlessHost) -> Option<SceneBackground> {
    host.sink().version().map(|version| version.background())
}

/// The colour a view was first given is the window's from the first frame;
/// a new colour is the next frame's, an equal one changes nothing, and none
/// leaves the window's colour as it is.
///
/// Red-check: drop `init_state`'s apply and the first frame clears to white;
/// drop the apply in `did_update_view` and the second colour never reaches
/// the window.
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
    let mut host = HeadlessHost::new(HeadlessWindow::new(64, 64));
    host.attach(&app).expect("a fresh window");
    let _ = host.pump(FRAME);
    assert_eq!(
        background(&host),
        Some(SceneBackground::Opaque(dark)),
        "the first frame clears to the colour the view was given"
    );

    color.set(Some(OpaqueColor::BLACK));
    changed.notify_listeners();
    let _ = host.pump(FRAME);
    assert_eq!(
        background(&host),
        Some(SceneBackground::Opaque(OpaqueColor::BLACK))
    );

    color.set(None);
    changed.notify_listeners();
    let _ = host.pump(FRAME);
    assert_eq!(
        background(&host),
        Some(SceneBackground::Opaque(OpaqueColor::BLACK)),
        "a view given no colour leaves the window's"
    );
}
