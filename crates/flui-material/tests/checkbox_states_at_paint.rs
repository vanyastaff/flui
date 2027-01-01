//! A checkbox's state colours are read at paint (ADR-0423 §5): a hover or a
//! press repaints the box with its resolved outline and builds nothing beyond
//! the inner well's attach and detach of its painter; a theme, an override or
//! the error flag that changes with no state change repaints too; a resolver
//! that panics reaches the checkbox's error view.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use flui_material::{Checkbox, CheckboxThemeData, Theme, ThemeData};
use flui_objects::RenderErrorBox;
use flui_protocol::geometry::LogicalPoint;
use flui_sdk::painting::DrawOp;
use flui_sdk::painting::styling::{BorderSide, BorderStyle, Color};
use flui_sdk::widgets::{Semantics, SizedBox, WidgetState, WidgetStateProperty, WidgetStates};
use flui_testing::scenario::{HeldPointer, TestWindow, Tester, WindowSpec};

use crate::button_states_at_paint::{builds, well_painter_builds};

const IDLE: Color = Color::rgb(250, 250, 250);
const HOVERED: Color = Color::rgb(0, 0, 200);
const PRESSED: Color = Color::rgb(200, 0, 0);
const ERROR: Color = Color::rgb(0, 200, 0);

/// Inside the checkbox, and outside it.
const ON: LogicalPoint = LogicalPoint::new(24.0, 24.0);
const OFF: LogicalPoint = LogicalPoint::new(500.0, 500.0);

/// The outline's colour for `states`.
fn by_state(states: &WidgetStates) -> Color {
    if states.contains_state(WidgetState::Error) {
        ERROR
    } else if states.contains_state(WidgetState::Pressed) {
        PRESSED
    } else if states.contains_state(WidgetState::Hovered) {
        HOVERED
    } else {
        IDLE
    }
}

/// `checkbox` under a theme whose outline has the colour `outline` gives.
fn themed(checkbox: Checkbox, outline: impl Fn(&WidgetStates) -> Color + 'static) -> Theme {
    let mut theme = ThemeData::light();
    theme.checkbox_theme = Some(CheckboxThemeData {
        side: Some(WidgetStateProperty::resolve_with(
            move |states: &WidgetStates| {
                Some(BorderSide::new(outline(states), 2.0, BorderStyle::Solid))
            },
        )),
        ..CheckboxThemeData::default()
    });
    Theme::new(theme, Semantics::new().label("Agree").child(checkbox))
}

fn unchecked() -> Checkbox {
    Checkbox::new(false).on_changed(|_ctx, _next| {})
}

fn mount(view: Theme) -> Tester {
    Tester::mount_in(view, TestWindow::new(WindowSpec::new(48, 48)))
}

/// The colours of the outlines the last presented scene draws.
fn outlines(t: &mut Tester) -> Vec<Color> {
    [IDLE, HOVERED, PRESSED, ERROR]
        .into_iter()
        .filter(|color| {
            t.frame()
                .draw_list()
                .count(|op| matches!(op, DrawOp::DRRect { paint, .. } if paint.color == *color))
                > 0
        })
        .collect()
}

/// Red-check: rebuild the checkbox from its controller's listener on every
/// state change, and the press, the release and the leave each build. The
/// painter's own subscription is not what this pins: the well's ink repaints the
/// same layer on a hover.
/// ```diff
/// src/painted_control.rs
/// -        built != build
/// +        true || built != build
/// ```
#[test]
fn hovering_and_pressing_a_checkbox_repaints_without_building() {
    let (attach, detach) = well_painter_builds();
    let mut t = mount(themed(unchecked(), by_state));
    assert_eq!(outlines(&mut t), [IDLE]);
    let mouse = HeldPointer::mouse();

    let hovered = builds(&mut t, |t| mouse.move_to(t, ON));
    assert_eq!(outlines(&mut t), [HOVERED]);
    let pressed = builds(&mut t, |t| mouse.press(t, ON));
    assert_eq!(outlines(&mut t), [PRESSED]);
    let released = builds(&mut t, |t| {
        mouse.release(t);
        // The well holds `Pressed` a short while after a quick release.
        t.pump_for(Duration::from_millis(150));
    });
    assert_eq!(outlines(&mut t), [HOVERED]);
    let left = builds(&mut t, |t| mouse.move_to(t, OFF));
    assert_eq!(outlines(&mut t), [IDLE]);
    let at_rest = builds(&mut t, |t| t.pump_for(Duration::from_secs(2)));
    assert_eq!(
        (hovered, pressed, released, left, at_rest),
        (attach, 0, 0, 0, detach),
        "only the well's attach and detach of its painter build"
    );
    t.finish();
}

/// The fill, the mark and the outline are each painted with their own colour of
/// the theme.
#[test]
fn a_checkbox_paints_each_colour_of_its_theme() {
    let (fill, mark) = (Color::rgb(10, 20, 30), Color::rgb(40, 50, 60));
    let mut theme = ThemeData::light();
    theme.checkbox_theme = Some(CheckboxThemeData {
        fill_color: Some(WidgetStateProperty::all(Some(fill))),
        check_color: Some(WidgetStateProperty::all(Some(mark))),
        side: Some(WidgetStateProperty::all(Some(BorderSide::new(
            IDLE,
            2.0,
            BorderStyle::Solid,
        )))),
        ..CheckboxThemeData::default()
    });
    let checked = Checkbox::new(true).on_changed(|_ctx, _next| {});
    let mut t = mount(Theme::new(
        theme,
        Semantics::new().label("Agree").child(checked),
    ));
    assert_eq!(outlines(&mut t), [IDLE]);
    let commands = t.frame().draw_list();
    let drawn = |wanted: fn(&DrawOp) -> Option<Color>, color| {
        commands.count(|op| wanted(op) == Some(color))
    };
    let boxed = |op: &DrawOp| match op {
        DrawOp::RRect { paint, .. } => Some(paint.color),
        _ => None,
    };
    let stroked = |op: &DrawOp| match op {
        DrawOp::Path { paint, .. } => Some(paint.color),
        _ => None,
    };
    assert_eq!((drawn(boxed, fill), drawn(stroked, mark)), (1, 1));
    t.finish();
}

/// A theme that changes together with the value and the handler resolves the
/// new states against the new theme alone.
///
/// Red-check: leave `Disabled` to the well's node, and the new theme is asked for
/// an enabled selection first; write the states outside `before_build`, and the old theme's
/// resolver runs for a selection it never showed.
/// ```diff
/// src/painted_control.rs
/// -            self.states.update(WidgetState::Disabled, !interactive);
/// +            let _ = interactive;
/// ```
/// ```diff
/// src/painted_control.rs
/// -        self.source.before_build(|| {
/// -            self.states.update(WidgetState::Disabled, !interactive);
/// -            self.states.update(WidgetState::Selected, selected);
/// -        });
/// +        self.states.update(WidgetState::Disabled, !interactive);
/// +        self.states.update(WidgetState::Selected, selected);
/// ```
#[test]
fn a_replaced_theme_never_resolves_the_states_of_the_new_view() {
    let resolves = Rc::new(Cell::new(0_u32));
    let counted = Rc::clone(&resolves);
    let mut t = mount(themed(unchecked(), move |_| {
        counted.set(counted.get() + 1);
        IDLE
    }));
    resolves.set(0);
    let partial = Rc::new(Cell::new(0_u32));
    let counted = Rc::clone(&partial);
    t.replace_root(themed(Checkbox::new(true), move |states| {
        let whole = WidgetStates::from(WidgetState::Selected).with_state(WidgetState::Disabled);
        if *states != whole {
            counted.set(counted.get() + 1);
        }
        HOVERED
    }));
    t.pump();
    assert_eq!(resolves.get(), 0, "the replaced theme is not asked again");
    assert_eq!(partial.get(), 0, "the new theme sees both states written");
    assert_eq!(outlines(&mut t), [HOVERED]);
    t.finish();
}

/// A checkbox removed with the pointer down on it runs no resolver as it goes.
#[test]
fn a_checkbox_removed_while_pressed_resolves_nothing() {
    let resolves = Rc::new(Cell::new(0_u32));
    let counted = Rc::clone(&resolves);
    let mut t = mount(themed(unchecked(), move |states| {
        counted.set(counted.get() + 1);
        by_state(states)
    }));
    let mouse = HeldPointer::mouse();
    mouse.move_to(&mut t, ON);
    mouse.press(&mut t, ON);
    assert_eq!(outlines(&mut t), [PRESSED]);
    resolves.set(0);
    t.replace_root(SizedBox::new(48.0, 48.0));
    t.pump();
    assert_eq!(resolves.get(), 0);
    t.finish();
}

/// What the build alone changes reaches the painter, which keeps its source:
/// the theme, the error flag, the selected colours and the value.
///
/// Red-check: store the record in the build's commit without notifying, or
/// return no source from the painter's `repaint`, and the scene keeps the old
/// outline.
/// ```diff
/// src/checkbox.rs
/// -        Some(Rc::clone(&self.source) as Rc<dyn Listenable>)
/// +        None
/// ```
#[test]
fn a_checkbox_changed_with_no_state_change_repaints() {
    let mut t = mount(themed(unchecked(), |_| IDLE));
    assert_eq!(outlines(&mut t), [IDLE]);
    t.replace_root(themed(unchecked(), |_| HOVERED));
    t.pump();
    assert_eq!(outlines(&mut t), [HOVERED], "another theme");

    t.replace_root(themed(unchecked(), by_state));
    t.pump();
    t.replace_root(themed(unchecked().is_error(true), by_state));
    t.pump();
    assert_eq!(outlines(&mut t), [ERROR], "the error flag");

    let filled = |t: &mut Tester, color: Color| {
        t.frame()
            .draw_list()
            .count(|op| matches!(op, DrawOp::RRect { paint, .. } if paint.color == color))
    };
    let (first, second) = (Color::rgb(10, 20, 30), Color::rgb(40, 50, 60));
    let checked = |color| {
        Checkbox::new(true)
            .on_changed(|_ctx, _next| {})
            .active_color(color)
    };
    t.replace_root(themed(checked(first), by_state));
    t.pump();
    assert_eq!(filled(&mut t, first), 1, "the value selects the box");
    t.replace_root(themed(checked(second), by_state));
    t.pump();
    assert_eq!(
        (filled(&mut t, first), filled(&mut t, second)),
        (0, 1),
        "another active colour"
    );
    t.finish();
}

/// The outline's resolver refuses `Hovered` twice, the listener's resolve and
/// the build's: the hover raises nothing, the build does, and its boundary
/// contains it. The checkbox then builds again and paints its hover.
///
/// Red-check: skip the rebuild on a resolver's panic, and no build raises it.
/// ```diff
/// src/state_source.rs
///                  discard_payload(payload);
///              }
/// -            rebuild();
/// ```
#[test]
fn a_checkbox_resolver_that_panics_on_hover_reaches_the_error_view() {
    const REFUSAL: &str = "the outline resolver refuses Hovered";
    let refusals = Rc::new(Cell::new(2_u32));
    let left = Rc::clone(&refusals);
    let mut t = mount(themed(unchecked(), move |states| {
        if states.contains_state(WidgetState::Hovered) && left.get() > 0 {
            left.set(left.get() - 1);
            panic!("{REFUSAL}");
        }
        by_state(states)
    }));
    let mouse = HeldPointer::mouse();
    let ((), log) = flui_testing::log_capture::capture(|| mouse.move_to(&mut t, ON));
    assert_eq!(refusals.get(), 0, "the listener and the build resolved");
    let log = log.to_string();
    let raised = log.lines().filter(|line| {
        line.contains("lifecycle hook panicked; contained") && line.contains(REFUSAL)
    });
    assert_eq!(raised.count(), 1, "{log}");
    assert_eq!(t.frame().render_all::<RenderErrorBox>().len(), 0);
    assert_eq!(outlines(&mut t), [HOVERED]);
    t.finish();
}
