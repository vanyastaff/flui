//! `Tooltip`: the plain tooltip of Material 3, and the buttons that carry one.

use std::time::Duration;

use flui_material::{BackButton, IconButton, MaterialApp, ThemeData, Tooltip};
use flui_objects::{RenderContainer, RenderParagraph};
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::locator::Locator;
use flui_protocol::wire::Role;
use flui_rendering::layout::Mounted;
use flui_sdk::geometry::Rect;
use flui_sdk::painting::Alignment;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{Align, Icon, SizedBox};
use flui_testing::scenario::{Find, HeldPointer, TestWindow, Tester, WindowSpec, find};

fn mount(button: impl IntoView) -> Tester {
    let app = MaterialApp::new(Align::new(Alignment::TOP_CENTER).child(button));
    let mut t = Tester::mount_in(app, TestWindow::new(WindowSpec::new(400, 300)));
    // The keyboard brings the focus to the button, and the tip with it.
    t.press_keys(&["Tab"]);
    t.pump_for(Duration::from_millis(16));
    t.pump_for(Duration::from_millis(16));
    t
}

fn rect_of<R: std::any::Any>(t: &mut Tester) -> Rect {
    let mut frame = t.frame();
    let only = frame.only::<R>().expect("one render object of the type");
    only.rect().expect("it is laid out")
}

/// The tip is the theme's inverse surface, its words wrap at 200 px, and they name the button.
///
/// Red-check: a long tip is one line.
/// ```diff
/// src/tooltip.rs
/// -            MAX_WIDTH,
/// +            f64::INFINITY,
/// ```
/// The button is given none.
/// ```diff
/// src/icon_button.rs
/// -            Some(message) => Tooltip::new(Rc::clone(message), button).boxed(),
/// +            Some(_) => button,
/// ```
#[test]
fn the_tip_of_an_icon_button_is_plain() {
    let words = "Moves the letter to the archive, where it stays for a year";
    let button = IconButton::new(Icon::none().size(24.0)).tooltip(words);
    let mut t = mount(button.on_pressed(|_ctx| {}));

    let tip = rect_of::<Mounted<RenderContainer>>(&mut t);
    assert!(tip.width() <= 200.0, "{tip:?}");
    assert!(tip.height() > 35.0, "two lines or more: {tip:?}");
    let text = rect_of::<RenderParagraph>(&mut t);
    assert_eq!(
        (text.left(), text.top()),
        (tip.left() + 8.0, tip.top() + 4.0)
    );
    let surface = (t.frame())
        .read::<Mounted<RenderContainer>, String>(&find::root(), |tip| {
            format!("{:?}", tip.configuration().decoration())
        })
        .expect("the tip is decorated");
    let inverse = format!("{:?}", ThemeData::light().color_scheme.inverse_surface);
    assert!(surface.contains(&inverse), "{surface}");

    let _ = t.read(&Find::from_locator(Locator::role(Role::Button).name(words)));
    t.finish();
}

/// The back button shows the word it is named by.
///
/// Red-check: it has the name alone.
/// ```diff
/// src/back_button.rs
/// -        let mut button = IconButton::new(icon).tooltip(label);
/// +        let mut button = IconButton::new(icon);
/// ```
#[test]
fn the_back_button_shows_its_name() {
    let mut t = mount(BackButton::new().on_pressed(|_ctx| {}));
    let tip = rect_of::<Mounted<RenderContainer>>(&mut t);
    assert_eq!(tip.height(), 24.0, "one line");
    let _ = t.read(&Find::from_locator(
        Locator::role(Role::Button).name("Back"),
    ));
    t.finish();
}

/// The time the pointer rests before the tip shows can be set.
///
/// Red-check: the time is not handed on.
/// ```diff
/// src/tooltip.rs
/// -        self.hover_delay = Some(delay);
/// +        let _ = delay;
/// ```
#[test]
fn a_tip_waits_as_long_as_it_is_told() {
    let tip = Tooltip::new("Cut", SizedBox::new(100.0, 40.0)).hover_delay(Duration::from_secs(2));
    let app = MaterialApp::new(Align::new(Alignment::TOP_LEFT).child(tip));
    let mut t = Tester::mount_in(app, TestWindow::new(WindowSpec::new(400, 300)));
    HeldPointer::mouse().move_to(&mut t, LogicalPoint::new(50.0, 20.0));
    t.pump_for(Duration::from_millis(1500));
    assert!(t.frame().only::<Mounted<RenderContainer>>().is_err());
    t.pump_for(Duration::from_millis(600));
    t.pump_for(Duration::from_millis(16));
    let _ = rect_of::<Mounted<RenderContainer>>(&mut t);
    t.finish();
}
