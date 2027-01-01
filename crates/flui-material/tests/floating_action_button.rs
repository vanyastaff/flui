//! `FloatingActionButton` mounted in a window, proving what only a mount can: the M3 default
//! token table resolved against the lifecycle-synced `WidgetStatesController` (not a hand-built
//! `WidgetStates` value, which `floating_action_button.rs`'s own unit tests already cover), a
//! click pressing it, and the 56×56 geometry a `Scaffold`'s `floating_action_button` slot lays
//! out. Each FAB's icon is labelled, as an application labels an icon-only button, since the end
//! of a test audits the window and refuses an unnamed control.

use std::time::Duration;

use flui_material::{FabThemeData, FloatingActionButton, Scaffold, Theme, ThemeData};
use flui_objects::RenderPhysicalModel;
use flui_protocol::geometry::{LogicalPoint, LogicalRect};
use flui_protocol::tree::outline;
use flui_protocol::wire::{ActionName, Role};
use flui_rendering::layout::Mounted;
use flui_sdk::painting::DrawOp;
use flui_sdk::painting::styling::Color;
use flui_sdk::widgets::{Icon, SizedBox};
use flui_testing::scenario::{HeldPointer, TestWindow, Tester, WindowSpec, find};

use crate::button_states_at_paint::{builds, well_painter_builds};

/// A 24-point icon labelled "Add", the FAB's child.
fn add_icon() -> Icon {
    Icon::none().size(24.0).semantic_label("Add")
}

/// The window a FAB fills: 56 by 56.
fn fab_window() -> TestWindow {
    TestWindow::new(WindowSpec::new(56, 56))
}

/// The middle cascade tier, proven end to end: a
/// `ThemeData.floating_action_button_theme` with a custom
/// `background_color`/`elevation` reaches the mounted `Material` — both the
/// enabled-default and (per `resolve_elevation`'s doc comment) the disabled
/// tier of the elevation state chain.
#[test]
fn fab_theme_slot_reaches_the_mounted_materials_color_and_elevation() {
    let themed_background = Color::rgb(70, 80, 90);
    let mut theme = ThemeData::light();
    theme.floating_action_button_theme = Some(FabThemeData {
        background_color: Some(themed_background),
        elevation: Some(12.0),
        ..Default::default()
    });

    let mut t = Tester::mount_in(
        Theme::new(
            theme,
            FloatingActionButton::new()
                .child(add_icon())
                .on_pressed(|_ctx| {}),
        ),
        fab_window(),
    );

    let (color, elevation) = t
        .frame()
        .read::<Mounted<RenderPhysicalModel>, (Color, f64)>(&find::root(), |material| {
            let material = material.configuration();
            (material.color(), material.elevation())
        })
        .expect("Material must mount");
    assert_eq!(
        color, themed_background,
        "a configured floating_action_button_theme.background_color must reach the mounted \
         Material",
    );
    assert_eq!(
        elevation, 12.0,
        "a configured floating_action_button_theme.elevation must reach the enabled tier",
    );
    t.finish();
}

/// Mirrors `tests/scaffold.rs`'s own FAB-slot geometry tests, but with a real
/// `FloatingActionButton` (56x56 via its own `ConstrainedBox`, not a stand-in `SizedBox`)
/// proving this crate's `FAB_SIZE` constant reaches the Scaffold's `floating_action_button`
/// slot unmodified. The FAB is read as the button a screen reader finds, in window coordinates.
///
/// `FloatingActionButtonLocation.endFloat`: kFloatingActionButtonMargin (16) from the right edge
/// and bottom safe area, with a zero `min_view_padding_bottom`/`min_insets` here (the window's
/// default `MediaQuery`) — the flat-margin case `scaffold.rs`'s own delegate tests already pin
/// exactly, repeated here end to end through a real `FloatingActionButton`.
#[test]
fn mounted_geometry_in_a_scaffold_slot_is_exactly_56_by_56_at_the_end_float_position() {
    let mut t = Tester::mount_in(
        Theme::new(
            ThemeData::light(),
            Scaffold::new()
                .body(SizedBox::new(10.0, 10.0))
                .floating_action_button(
                    FloatingActionButton::new()
                        .child(add_icon())
                        .on_pressed(|_ctx| {}),
                ),
        ),
        TestWindow::new(WindowSpec::new(400, 800)),
    );

    let fab = t.rect(&find::button("Add"));
    assert_eq!(
        fab,
        LogicalRect::new(400.0 - 16.0 - 56.0, 800.0 - 56.0 - 16.0, 56.0, 56.0),
        "the mounted FloatingActionButton's own ConstrainedBox must pin it to exactly 56x56, \
         regardless of the Scaffold's loose FAB constraints, at the end float position",
    );
    t.finish();
}

/// A floating action button is a button to assistive technology, as
/// Flutter's `RawMaterialButton` beneath it is: enabled, it offers the click,
/// which presses it; without `on_pressed` it says it is disabled and offers
/// none. Its child's label is the button's own.
///
/// Red-check: drop the well's description (the label's node is no button).
/// ```diff
/// src/floating_action_button.rs
/// -            .description(Description::container(SemanticsRole::Button))
/// ```
#[test]
fn a_floating_action_button_is_a_button_node_enabled_or_disabled() {
    use flui_sdk::widgets::Text;
    use std::cell::Cell;
    use std::rc::Rc;

    for enabled in [true, false] {
        let name = if enabled { "enabled" } else { "disabled" };
        let pressed = Rc::new(Cell::new(0_u32));
        let mut fab = FloatingActionButton::new().child(Text::new("Add"));
        if enabled {
            let pressed = Rc::clone(&pressed);
            fab = fab.on_pressed(move |_ctx| pressed.set(pressed.get() + 1));
        }
        let mut t = Tester::mount_in(Theme::new(ThemeData::light(), fab), fab_window());
        let add = find::text("Add");
        let node = t.read(&add);
        let shown = outline(&t.snapshot().nodes);
        assert_eq!(node.role, Role::Button, "{name}:\n{shown}");
        assert_eq!(node.disabled, !enabled, "{name}:\n{shown}");
        assert_eq!(
            node.actions.contains(&ActionName::Invoke),
            enabled,
            "{name}:\n{shown}"
        );
        if enabled {
            t.semantics_action(&add, ActionName::Invoke);
            t.pump();
            assert_eq!(pressed.get(), 1, "a click on the node presses the button");
        }
        t.finish();
    }
}

/// A FAB under a light theme that gives it `elevation`, enabled or not.
fn themed_fab(elevation: f64, enabled: bool) -> Theme {
    let mut theme = ThemeData::light();
    theme.floating_action_button_theme = Some(FabThemeData {
        elevation: Some(elevation),
        ..FabThemeData::default()
    });
    let fab = FloatingActionButton::new().child(add_icon());
    let fab = if enabled {
        fab.on_pressed(|_ctx| {})
    } else {
        fab
    };
    Theme::new(theme, fab)
}

/// An elevation the surface shows as none is one value to the FAB: building it again with that
/// elevation repaints nothing.
///
/// Red-check: commit the elevation as the theme gives it, and each build commits a `NaN` that
/// differs from the last one.
/// ```diff
/// src/floating_action_button.rs
/// -        ((RenderPhysicalModel::shadow_elevation(elevation),), ())
/// +        ((elevation,), ())
/// ```
#[test]
fn a_fab_with_an_elevation_that_shows_none_is_not_repainted_by_a_build() {
    let mut t = Tester::mount_in(themed_fab(f64::NAN, true), fab_window());
    let shadows = |t: &mut Tester| {
        t.frame()
            .draw_list()
            .count(|op| matches!(op, DrawOp::Shadow { .. }))
    };
    assert_eq!(shadows(&mut t), 0);
    t.replace_root(themed_fab(f64::NAN, true));
    let report = t.frame().report().pipeline;
    assert_eq!(report.nodes_painted, 0, "{report:#?}");
    t.finish();
}

/// Hovering and pressing a FAB repaint its surface at the state's elevation,
/// 8 under a hover and 6 pressed, and build nothing beyond the inner well's
/// attach and detach of its painter; a theme that changes with no state change
/// repaints too.
///
/// Red-check: give the surface the elevation the build resolves, and the hover
/// leaves the shadow at rest.
/// ```diff
/// src/floating_action_button.rs
/// -                .elevation(PaintValue::live(
/// -                    Rc::clone(self.control.source()),
/// -                    SURFACE_ELEVATION,
/// -                ))
/// +                .elevation(enabled_elevation)
/// ```
#[test]
fn hovering_and_pressing_a_fab_repaints_without_building() {
    let themed = |elevation| themed_fab(elevation, true);
    let shadow = |t: &mut Tester| {
        t.frame()
            .draw_list()
            .iter()
            .find_map(|command| match &command.op {
                DrawOp::Shadow { elevation, .. } => Some(*elevation),
                _ => None,
            })
    };
    let (attach, detach) = well_painter_builds();
    let mut t = Tester::mount_in(themed(12.0), fab_window());
    assert_eq!(shadow(&mut t), Some(12.0));
    let mouse = HeldPointer::mouse();
    let (on, off) = (
        LogicalPoint::new(28.0, 28.0),
        LogicalPoint::new(500.0, 500.0),
    );

    let hovered = builds(&mut t, |t| mouse.move_to(t, on));
    assert_eq!(shadow(&mut t), Some(8.0));
    let pressed = builds(&mut t, |t| mouse.press(t, on));
    assert_eq!(shadow(&mut t), Some(6.0));
    let released = builds(&mut t, |t| {
        mouse.release(t);
        t.pump_for(Duration::from_millis(150));
    });
    assert_eq!(shadow(&mut t), Some(8.0));
    let left = builds(&mut t, |t| mouse.move_to(t, off));
    assert_eq!(shadow(&mut t), Some(12.0));
    let at_rest = builds(&mut t, |t| t.pump_for(Duration::from_secs(2)));
    assert_eq!(
        (hovered, pressed, released, left, at_rest),
        (attach, 0, 0, 0, detach),
        "only the well's attach and detach of its painter build"
    );

    // The states resolve against the view that follows them: no hover on a disabled button.
    mouse.move_to(&mut t, on);
    assert_eq!(shadow(&mut t), Some(8.0));
    t.replace_root(themed_fab(12.0, false));
    t.pump();
    assert_eq!(shadow(&mut t), Some(12.0), "disabled under the pointer");
    mouse.move_to(&mut t, off);

    t.replace_root(themed(3.0));
    t.pump();
    assert_eq!(shadow(&mut t), Some(3.0), "another theme");
    t.finish();
}
