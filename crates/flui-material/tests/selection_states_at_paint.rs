//! The state colours of `Radio` and `Switch` are read at paint (ADR-0423 §5):
//! a hover or a press repaints the control with its resolved colours and builds
//! nothing beyond the inner well's attach and detach of its painter; a theme or
//! an override that changes with no state change repaints too; a switch
//! hovered while it toggles keeps its motion.
//!
//! What the three selection controls share (`PaintedControl`: a replaced
//! theme, a removal while pressed, a resolver that panics) is pinned on the
//! checkbox, in `checkbox_states_at_paint.rs`.

use std::time::Duration;

use flui_material::{Radio, RadioThemeData, Switch, SwitchThemeData, Theme, ThemeData};
use flui_protocol::geometry::LogicalPoint;
use flui_sdk::painting::DrawOp;
use flui_sdk::painting::styling::Color;
use flui_sdk::view::{BoxedView, ViewExt};
use flui_sdk::widgets::{Semantics, WidgetState, WidgetStateProperty, WidgetStates};
use flui_testing::scenario::{HeldPointer, TestWindow, Tester, WindowSpec};

use crate::button_states_at_paint::{builds, well_painter_builds};

const IDLE: Color = Color::rgb(250, 250, 250);
const HOVERED: Color = Color::rgb(0, 0, 200);
const PRESSED: Color = Color::rgb(200, 0, 0);
const DISABLED: Color = Color::rgb(0, 200, 0);

/// Inside either control, and outside it.
const ON: LogicalPoint = LogicalPoint::new(24.0, 24.0);
const OFF: LogicalPoint = LogicalPoint::new(500.0, 500.0);

fn by_state(states: &WidgetStates) -> Color {
    if states.contains_state(WidgetState::Disabled) {
        DISABLED
    } else if states.contains_state(WidgetState::Pressed) {
        PRESSED
    } else if states.contains_state(WidgetState::Hovered) {
        HOVERED
    } else {
        IDLE
    }
}

/// A theme whose radio ring and switch thumb have the colour `color` gives. The
/// thumb is opaque, so its blend over the surface leaves the colour as it is.
fn theme(color: fn(&WidgetStates) -> Color) -> ThemeData {
    let property = || {
        Some(WidgetStateProperty::resolve_with(
            move |states: &WidgetStates| Some(color(states)),
        ))
    };
    let mut theme = ThemeData::light();
    theme.radio_theme = Some(RadioThemeData {
        fill_color: property(),
        ..RadioThemeData::default()
    });
    theme.switch_theme = Some(SwitchThemeData {
        thumb_color: property(),
        ..SwitchThemeData::default()
    });
    theme
}

fn under(theme: ThemeData, control: BoxedView) -> Theme {
    Theme::new(theme, Semantics::new().label("Choice").child(control))
}

/// An unselected control of each kind, with a handler when `enabled`.
type Control = fn(enabled: bool) -> BoxedView;

const CONTROLS: [(&str, Control); 2] = [("radio", radio), ("switch", switch)];

fn radio(enabled: bool) -> BoxedView {
    let radio = Radio::new(1, Some(0));
    if enabled {
        radio.on_changed(|_ctx, _next| {}).boxed()
    } else {
        radio.boxed()
    }
}

fn switch(enabled: bool) -> BoxedView {
    let switch = Switch::new(false);
    if enabled {
        switch.on_changed(|_ctx, _next| {}).boxed()
    } else {
        switch.boxed()
    }
}

fn mount(view: Theme) -> Tester {
    Tester::mount_in(view, TestWindow::new(WindowSpec::new(60, 48)))
}

/// The colours of the circles the last presented scene draws, a radio's ring
/// and dot or a switch's thumb, in paint order. The ink's ripple is a translucent
/// circle and is left out.
fn circles(t: &mut Tester) -> Vec<Color> {
    t.frame()
        .draw_list()
        .iter()
        .filter_map(|command| match &command.op {
            DrawOp::Circle { paint, .. } if paint.color.is_opaque() => Some(paint.color),
            _ => None,
        })
        .collect()
}

/// Red-check: rebuild the control from its controller's listener on every state
/// change, and the press, the release and the leave each build.
/// ```diff
/// src/painted_control.rs
/// -        built != build
/// +        true || built != build
/// ```
#[test]
fn hovering_and_pressing_a_radio_or_a_switch_repaints_without_building() {
    let (attach, detach) = well_painter_builds();
    for (name, control) in CONTROLS {
        let mut t = mount(under(theme(by_state), control(true)));
        assert_eq!(circles(&mut t), [IDLE], "{name}");
        let mouse = HeldPointer::mouse();

        let hovered = builds(&mut t, |t| mouse.move_to(t, ON));
        assert_eq!(circles(&mut t), [HOVERED], "{name}");
        let pressed = builds(&mut t, |t| mouse.press(t, ON));
        assert_eq!(circles(&mut t), [PRESSED], "{name}");
        let released = builds(&mut t, |t| {
            mouse.release(t);
            t.pump_for(Duration::from_millis(150));
        });
        assert_eq!(circles(&mut t), [HOVERED], "{name}");
        let left = builds(&mut t, |t| mouse.move_to(t, OFF));
        assert_eq!(circles(&mut t), [IDLE], "{name}");
        let at_rest = builds(&mut t, |t| t.pump_for(Duration::from_secs(2)));
        assert_eq!(
            (hovered, pressed, released, left, at_rest),
            (attach, 0, 0, 0, detach),
            "{name}: only the well's attach and detach of its painter build"
        );
        t.finish();
    }
}

/// What the build alone changes reaches the painter, which keeps its source:
/// the theme, the handler and the colour the view names.
///
/// Red-check: return no source from the painter's `repaint`, and the scene
/// keeps the colour of the first theme.
/// ```diff
/// src/radio.rs
/// -        Some(Rc::clone(&self.source) as Rc<dyn Listenable>)
/// +        None
/// ```
#[test]
fn a_radio_or_a_switch_changed_with_no_pointer_repaints() {
    for (name, control) in CONTROLS {
        let mut t = mount(under(theme(|_| IDLE), control(true)));
        assert_eq!(circles(&mut t), [IDLE], "{name}");
        t.replace_root(under(theme(|_| HOVERED), control(true)));
        t.pump();
        assert_eq!(circles(&mut t), [HOVERED], "{name}: another theme");
        t.replace_root(under(theme(by_state), control(false)));
        t.pump();
        assert_eq!(circles(&mut t), [DISABLED], "{name}: no handler");
        t.finish();
    }

    let (first, second) = (Color::rgb(10, 20, 30), Color::rgb(40, 50, 60));
    let chosen = |color| {
        let radio = Radio::new(1, Some(1)).active_color(color);
        under(theme(by_state), radio.on_changed(|_ctx, _next| {}).boxed())
    };
    let mut t = mount(chosen(first));
    assert_eq!(circles(&mut t), [first; 2], "the ring and the dot");
    t.replace_root(chosen(second));
    t.pump();
    assert_eq!(circles(&mut t), [second; 2], "another active colour");
    t.finish();

    let on = |color| {
        let switch = Switch::new(true).active_thumb_color(color);
        under(theme(by_state), switch.on_changed(|_ctx, _next| {}).boxed())
    };
    let mut t = mount(on(first));
    assert_eq!(circles(&mut t), [first], "the thumb");
    t.replace_root(on(second));
    t.pump();
    assert_eq!(circles(&mut t), [second], "another active thumb colour");
    t.finish();
}

/// A switch's thumb takes the colour its place between the two ends gives, and
/// a hover during the toggle takes both hovered ends and leaves the motion.
///
/// Red-check: resolve one end for both, or keep the switch from hearing its
/// position, and the thumb's colour is not its place's.
/// ```diff
/// src/switch.rs
/// -            on: self.resolve_end(states.with_state(WidgetState::Selected)),
/// +            on: self.resolve_end(states.without_state(WidgetState::Selected)),
/// ```
#[test]
fn a_switch_hovered_during_a_toggle_blends_its_hovered_ends() {
    const RESTING: [Color; 2] = [Color::rgb(0, 100, 0), Color::rgb(200, 100, 0)];
    const HOVERING: [Color; 2] = [Color::rgb(0, 100, 80), Color::rgb(200, 100, 80)];
    fn ends(states: &WidgetStates) -> Color {
        let [off, on] = if states.contains_state(WidgetState::Hovered) {
            HOVERING
        } else {
            RESTING
        };
        if states.contains_state(WidgetState::Selected) {
            on
        } else {
            off
        }
    }
    /// How far the thumb has travelled, its centre between 20 and 40, once its
    /// colour is held to that place between `off` and `on`.
    fn travelled(t: &mut Tester, [off, on]: [Color; 2]) -> f64 {
        let list = t.frame().draw_list();
        let (x, color) = list
            .iter()
            .find_map(|command| match &command.op {
                DrawOp::Circle { center, paint, .. } if paint.color.is_opaque() => Some((
                    command.transform.transform_point(center.x, center.y).0,
                    paint.color,
                )),
                _ => None,
            })
            .expect("the switch paints its thumb as an opaque circle");
        let place = (x - 20.0) / 20.0;
        assert_eq!(color, Color::lerp(off, on, place), "at {place}");
        place
    }
    let at = |value| {
        under(
            theme(ends),
            Switch::new(value).on_changed(|_ctx, _next| {}).boxed(),
        )
    };
    let mut t = mount(at(false));
    assert_eq!(travelled(&mut t, RESTING), 0.0);
    t.replace_root(at(true));
    t.pump();
    t.pump_for(Duration::from_millis(100));
    let before = travelled(&mut t, RESTING);
    assert!(before > 0.0 && before < 1.0, "{before}");

    HeldPointer::mouse().move_to(&mut t, ON);
    let after = travelled(&mut t, HOVERING);
    assert!(before <= after && after < 1.0, "{before} then {after}");
    t.pump_for(Duration::from_secs(1));
    assert_eq!(travelled(&mut t, HOVERING), 1.0);
    t.finish();
}
