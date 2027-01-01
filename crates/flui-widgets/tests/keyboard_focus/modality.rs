//! The focus ring follows the input modality: keyboard and assistive
//! technology show it, a pointer hides it, and a stray modifier release left
//! over from switching windows changes nothing.

use std::cell::RefCell;
use std::rc::Rc;

use flui_objects::FocusRingStyle;
use flui_painting::styling::Color;
use flui_painting::{Alignment, DrawOp};
use flui_platform::input::keyboard::{Key, NamedKey};
use flui_protocol::geometry::LogicalPoint;
use flui_testing::a11y::{Action, ActionRequest, TreeId};
use flui_widgets::{Align, DefaultFocusRingStyle, Focus, RawButton, Text};

use super::{press, tab, up};
use flui_testing::scenario::gesture::{Gesture, Pointer};
use flui_testing::scenario::{TestWindow, Tester, WindowSpec};
use flui_view::View;

const STYLE: FocusRingStyle = FocusRingStyle {
    outer: Color::rgb(200, 0, 0),
    inner: Color::rgb(0, 200, 0),
    outer_width: 2.0,
    inner_width: 1.0,
};

/// `content` at the top left of a window of 400 by 400, with space beside it.
fn window(content: impl View) -> Tester {
    let content = Align::new(Alignment::TOP_LEFT).child(content);
    Tester::mount_in(content, TestWindow::new(WindowSpec::new(400, 400)))
}

/// A themed button labelled `Go`.
fn app() -> Tester {
    let mut app = window(DefaultFocusRingStyle::new(
        STYLE,
        RawButton::new(Text::new("Go")).on_pressed(|_ctx| {}),
    ));
    app.pump();
    app
}

/// Whether the last frame painted both bands of the ring.
fn ring_painted(app: &mut Tester) -> bool {
    let colors: Vec<Color> = app
        .frame()
        .shown_commands()
        .into_iter()
        .filter_map(|command| match command.command.op {
            DrawOp::Rect { paint, .. }
            | DrawOp::RRect { paint, .. }
            | DrawOp::DRRect { paint, .. }
            | DrawOp::Path { paint, .. }
            | DrawOp::Line { paint, .. } => Some(paint.color),
            _ => None,
        })
        .collect();
    let outer = colors.contains(&STYLE.outer);
    let inner = colors.contains(&STYLE.inner);
    assert_eq!(outer, inner, "the ring paints both of its bands or neither");
    outer
}

fn tab_in(app: &mut Tester) {
    assert!(tab(app), "Tab focuses the button");
    app.pump();
}

/// Tab shows the ring on the focused button.
fn tab_shows_the_ring() {
    let mut app = app();
    assert!(!ring_painted(&mut app), "nothing is focused yet");
    tab_in(&mut app);
    assert!(ring_painted(&mut app), "focus Tab moved is shown");
    app.finish();
}

/// Assistive technology moving focus shows the ring, as Tab does.
fn assistive_focus_shows_the_ring() {
    let mut app = app();
    app.pump();
    let tree = app.platform().accessibility_tree();
    let button = tree
        .find_by_label("Go")
        .unwrap_or_else(|error| panic!("the button: {error}\n{}", tree.describe()));
    assert!(
        button.supports_action(Action::Focus),
        "the button offers assistive focus:\n{}",
        tree.describe()
    );
    app.platform()
        .accessibility_action(ActionRequest {
            action: Action::Focus,
            target_tree: TreeId::ROOT,
            target_node: button.id(),
            data: None,
        })
        .expect("the focus action resolves");
    app.pump();
    app.pump();
    assert!(
        app.platform().focus_manager().primary_focus().is_some(),
        "the button took focus"
    );
    assert!(
        ring_painted(&mut app),
        "focus assistive technology moved is shown"
    );
    app.finish();
}

/// A mouse click at `(x, y)`.
fn click(app: &mut Tester, x: f64, y: f64) {
    app.perform(
        &Gesture::new()
            .pointer(Pointer::mouse(LogicalPoint::new(x, y)).down().up())
            .build(),
    );
    app.pump();
}

/// A click on the button presses it without showing the ring, focused or
/// not.
fn a_click_shows_no_ring() {
    let mut app = app();
    click(&mut app, 4.0, 4.0);
    assert!(!ring_painted(&mut app), "a click alone shows no ring");
    tab_in(&mut app);
    assert!(ring_painted(&mut app));
    click(&mut app, 4.0, 4.0);
    assert!(
        !ring_painted(&mut app),
        "a click on the focused button hides its ring"
    );
    app.finish();
}

/// A pointer press hides the ring of a button that keeps the focus.
fn pointer_input_hides_the_ring() {
    let mut app = app();
    tab_in(&mut app);
    let manager = app.platform().focus_manager();
    let focused = manager.primary_focus();
    // Beside the button: the press reaches the runtime, not the button.
    click(&mut app, 390.0, 390.0);
    assert!(
        !ring_painted(&mut app),
        "focus is not shown once the pointer is in use"
    );
    assert_eq!(
        manager.primary_focus().map(|node| node.id()),
        focused.map(|node| node.id()),
        "the button keeps the focus"
    );
    app.finish();
}

/// After a pointer press, the Alt release a window switch leaves behind and a
/// lone modifier press do not bring the ring back; the next Tab does.
fn a_stray_modifier_does_not_show_the_ring() {
    let mut app = app();
    tab_in(&mut app);
    click(&mut app, 390.0, 390.0);
    let alt = Key::Named(NamedKey::Alt);
    up(&mut app, &alt);
    let _ = press(&mut app, &alt);
    app.pump();
    assert!(
        !ring_painted(&mut app),
        "a modifier alone is not keyboard use"
    );
    let _ = tab(&mut app);
    app.pump();
    assert!(ring_painted(&mut app), "Tab is");
    app.finish();
}

/// `on_visible_focus_change` reports each edge of shown focus: Tab shows it,
/// a pointer press elsewhere hides it while the node keeps the primary
/// focus, and the next Tab shows it again.
fn visible_focus_change_reports_each_edge() {
    let edges = Rc::new(RefCell::new(Vec::new()));
    let recorded = Rc::clone(&edges);
    let mut app = window(Focus::new(Text::new("Go")).on_visible_focus_change(
        move |_ctx, shown| {
            recorded.borrow_mut().push(shown);
        },
    ));
    app.pump();
    tab_in(&mut app);
    assert_eq!(*edges.borrow(), [true], "Tab shows the focus");
    let manager = app.platform().focus_manager();
    let focused = manager.primary_focus().map(|node| node.id());
    click(&mut app, 390.0, 390.0);
    assert_eq!(
        manager.primary_focus().map(|node| node.id()),
        focused,
        "the node keeps the primary focus"
    );
    assert_eq!(*edges.borrow(), [true, false], "a pointer press hides it");
    let _ = tab(&mut app);
    app.pump();
    assert_eq!(
        *edges.borrow(),
        [true, false, true],
        "the next Tab shows it"
    );
    app.finish();
}
/// The ring shows for focus the keyboard or assistive technology moved, and
/// not once a pointer is in use.
#[test]
pub(crate) fn focus_indicator_follows_input_modality() {
    tab_shows_the_ring();
    assistive_focus_shows_the_ring();
    a_click_shows_no_ring();
    pointer_input_hides_the_ring();
    a_stray_modifier_does_not_show_the_ring();
    visible_focus_change_reports_each_edge();
}
