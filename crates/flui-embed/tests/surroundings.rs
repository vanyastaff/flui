//! What the interface is told of its surroundings, and what it tells the application.

use flui_foundation::geometry::{DevicePixelRatio, Size};
use flui_painting::FontCollection;
use flui_platform::{Cursor, CursorIcon};
use flui_rendering::testing::DrawList;
use flui_widgets::{EditableText, MouseRegion, SizedBox, Text, TextEditingController};

use web_time::Instant;

use crate::support::{Application, Panel};

/// A larger scale lays the interface out smaller, on as many pixels.
#[test]
fn a_new_scale_is_drawn_by_the_next_frame() {
    let mut app = Application::new(Panel::default());
    app.settle();
    let scale = DevicePixelRatio::try_new(2.0).expect("a scale");
    app.ui.resize(Size::new(400, 300), scale).expect("an area");
    let frame = app.turn().frame.expect("the scale changed");
    assert_eq!(frame.size(), Size::new(400, 300));
    let scene = flui_embed::testing::draw(frame).scene;
    let drawn = DrawList::of_scene(Some(&scene), |_| true);
    assert!(!drawn.is_empty());
}

/// The application is told which cursor to show.
#[test]
fn the_cursor_is_the_one_under_the_pointer() {
    let region = MouseRegion::new()
        .cursor(CursorIcon::Grab)
        .child(SizedBox::new(400.0, 300.0));
    let mut app = Application::new(region);
    app.settle();
    assert_eq!(app.ui.cursor(), Cursor::Icon(CursorIcon::Default));
    app.hover();
    app.settle();
    assert_eq!(app.ui.cursor(), Cursor::Icon(CursorIcon::Grab));
}

/// A field with the focus says where the application's input method goes.
#[test]
fn a_focused_field_is_the_text_input_target() {
    let node = flui_interaction::focus::FocusNode::new();
    let field = EditableText::new(TextEditingController::new(), node.clone());
    let mut app = Application::new(field);
    app.settle();
    assert_eq!(app.ui.text_input_target(), None);
    let _ = node.request_focus();
    app.settle();
    let target = app.ui.text_input_target().expect("the field has the focus");
    assert!(target.caret.is_some(), "it was laid out");
}

/// A font registered in the collection the interface was given is used from the next turn.
#[test]
fn a_font_registered_later_is_drawn_by_the_next_turn() {
    let fonts = FontCollection::new();
    let mut app = Application::with(Instant::now(), Text::new("text"), |options| {
        options.fonts(fonts.clone())
    });
    app.settle();
    assert!(app.turn().frame.is_none());
    fonts
        .register_font(include_bytes!(
            "../../flui-painting/assets/fonts/probe-sans-400.ttf"
        ))
        .expect("the face is accepted");
    assert!(app.turn().frame.is_some());
}
