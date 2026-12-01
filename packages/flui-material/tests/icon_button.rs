//! `IconButton` mounted in a window.
//!
//! `IconButton` rides the same `ButtonStyleButtonCore` composition
//! `ElevatedButton` does (only `default_style` differs, covered by
//! `icon_button.rs`'s own unit tests), so this file's job is narrower: prove
//! the parts unique to `IconButton` — its toggle state, its hover layer, a labelled icon naming
//! it, and (the part `icon_button.rs`'s unit tests structurally cannot reach, since
//! `IconButton::build` resolves `icon_color` against a `WidgetStates`
//! snapshot it builds itself, not `ButtonStyleButtonCore`'s own
//! `WidgetStatesController`) that the disabled/enabled/overridden icon color
//! actually reaches the `IconTheme` ancestor the icon child reads. Each button's icon is
//! labelled, as an application labels an icon-only button, since the end of a test audits the
//! window and refuses an unnamed control.

use std::cell::RefCell;
use std::rc::Rc;

use flui_material::{ButtonStyle, IconButton, IconButtonThemeData, Theme, ThemeData};
use flui_protocol::tree::outline;
use flui_protocol::wire::{ActionName, Checked, Role};
use flui_sdk::painting::styling::Color;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{Icon, IconTheme, IconThemeData, WidgetStateProperty};
use flui_testing::scenario::tree::children_of;
use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find};

/// The window an icon button fills: its 40 by 40 minimum size.
fn icon_button_window() -> TestWindow {
    TestWindow::new(WindowSpec::new(40, 40))
}

/// A 24-point icon with no glyph, labelled `label`: what names an icon-only button.
fn labelled_icon(label: &'static str) -> Icon {
    Icon::none().size(24.0).semantic_label(label)
}

/// Captures the ambient [`IconThemeData`] its parent publishes at build
/// time — the same probe shape `tests/scaffold.rs`'s `MediaQueryProbe` uses
/// for `MediaQuery`, applied here to prove `IconButton` actually threads its
/// resolved `icon_color`/`icon_size` down through a real `IconTheme`
/// ancestor, not just that `default_style`'s own `foreground_color` slot
/// resolves correctly in isolation (already covered by
/// `icon_button.rs`'s unit tests). It shows a 10-point labelled icon, which names the button.
#[derive(Clone, StatelessView)]
struct IconThemeProbe {
    captured: Rc<RefCell<Option<IconThemeData>>>,
}

impl StatelessView for IconThemeProbe {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        *self.captured.borrow_mut() = Some(IconTheme::of(ctx));
        Icon::none().size(10.0).semantic_label("Style")
    }
}

/// The middle cascade tier, proven end to end: a configured
/// `icon_button_theme.style.foreground_color` must reach the icon's
/// `IconTheme` — the same coalesce `resolve_property` performs for
/// `IconButton::build`'s widget-level override, here with a theme-tier value
/// and no widget-level override in the way.
pub fn icon_button_theme_slot_reaches_the_icons_icon_theme() {
    let themed_color = Color::rgb(30, 40, 50);
    let captured = Rc::new(RefCell::new(None));
    let probe = IconThemeProbe {
        captured: Rc::clone(&captured),
    };
    let mut theme = ThemeData::light();
    theme.icon_button_theme = Some(IconButtonThemeData {
        style: Some(ButtonStyle {
            foreground_color: Some(WidgetStateProperty::all(Some(themed_color))),
            ..Default::default()
        }),
    });

    let t = Tester::mount_in(
        Theme::new(theme, IconButton::new(probe).on_pressed(|_ctx| {})),
        icon_button_window(),
    );

    let resolved = captured
        .borrow()
        .clone()
        .expect("IconThemeProbe must have built at least once");
    assert_eq!(
        resolved.color,
        Some(themed_color),
        "a configured icon_button_theme.style.foreground_color must reach the icon's IconTheme",
    );
    t.finish();
}

/// A toggle button reports its selection as a toggle button's pressed state, both ways; a
/// button never made a toggle reports none.
pub fn a_toggle_icon_button_announces_its_selection() {
    let announced = |button: IconButton| {
        let mut t = Tester::mount_in(
            Theme::new(ThemeData::light(), button.on_pressed(|_ctx| {})),
            icon_button_window(),
        );
        let checked = t.read(&find::role(Role::Button)).checked;
        t.finish();
        checked
    };
    assert_eq!(
        announced(IconButton::new(labelled_icon("Favorite")).selected(true)),
        Some(Checked::True)
    );
    assert_eq!(
        announced(IconButton::new(labelled_icon("Favorite")).selected(false)),
        Some(Checked::False)
    );
    assert_eq!(
        announced(IconButton::new(labelled_icon("Favorite"))),
        None,
        "a plain button is not a toggle"
    );
}

/// A selected toggle's icon takes the scheme's `primary`, an unselected one stays
/// `on_surface_variant`, and a disabled one is dimmed whether selected or not.
pub fn a_selected_icon_button_takes_the_primary_color() {
    let theme = ThemeData::light();
    let colors = theme.color_scheme;
    let icon_color = |button: fn(IconThemeProbe) -> IconButton| {
        let captured = Rc::new(RefCell::new(None));
        let probe = IconThemeProbe {
            captured: Rc::clone(&captured),
        };
        let t = Tester::mount_in(
            Theme::new(theme.clone(), button(probe)),
            icon_button_window(),
        );
        t.finish();
        captured
            .borrow()
            .clone()
            .expect("IconThemeProbe must have built at least once")
            .color
    };
    assert_eq!(
        icon_color(|probe| IconButton::new(probe).selected(true).on_pressed(|_ctx| {})),
        Some(colors.primary),
    );
    assert_eq!(
        icon_color(|probe| IconButton::new(probe).selected(false).on_pressed(|_ctx| {})),
        Some(colors.on_surface_variant),
    );
    assert_eq!(
        icon_color(|probe| IconButton::new(probe).selected(true)),
        Some(colors.on_surface.with_opacity(0.38)),
        "disabled wins over selected",
    );
}

/// Selecting a toggle with a selected icon cross-fades from the plain icon to it, and only
/// the selected icon's label is heard from the first frame. The fade is read as the opacity of
/// each `RenderAnimatedOpacity` in the frame, one at rest and two mid-fade.
pub fn a_toggle_cross_fades_to_its_selected_icon() {
    use std::time::Duration;

    use flui_objects::RenderAnimatedOpacity;
    use flui_sdk::widgets::IconData;

    let button = |selected| {
        Theme::new(
            ThemeData::light(),
            IconButton::new(Icon::new(IconData::new(0xE87E)).semantic_label("Not favorite"))
                .selected_icon(Icon::new(IconData::new(0xE87D)).semantic_label("Favorite"))
                .selected(selected)
                .on_pressed(|_ctx| {}),
        )
    };
    let opacities = |t: &mut Tester| -> Vec<f64> {
        t.frame()
            .read_all::<RenderAnimatedOpacity, f64>(RenderAnimatedOpacity::opacity)
            .into_iter()
            .map(|(_, opacity)| opacity)
            .collect()
    };
    let mut t = Tester::mount_in(button(false), TestWindow::new(WindowSpec::new(40, 40)));
    assert_eq!(opacities(&mut t), [1.0], "one icon at rest");

    t.replace_root(button(true));
    t.pump();
    assert_eq!(
        t.read(&find::text("Favorite")).role,
        Role::Button,
        "the selected icon's label names the button"
    );
    assert!(
        t.try_read(&find::text("Not favorite")).is_err(),
        "the plain icon's label is gone at once"
    );
    t.pump_for(Duration::from_millis(125));
    let fading = opacities(&mut t);
    assert_eq!(fading.len(), 2, "both icons mid-fade: {fading:?}");
    assert!(
        fading.iter().all(|opacity| (opacity - 0.5).abs() < 0.05),
        "half in, half out: {fading:?}"
    );
    t.pump_for(Duration::from_millis(200));
    assert_eq!(opacities(&mut t), [1.0], "the plain icon is gone");
    t.finish();
}

/// A hovered toggle lays its state layer in `primary` while selected and in
/// `on_surface_variant` while not. The mouse moves onto the button's centre through the
/// window's input and stays there.
pub fn a_selected_icon_button_hovers_in_primary() {
    use flui_painting::DrawOp;
    use flui_testing::scenario::gesture::{Gesture, Pointer};

    let colors = ThemeData::light().color_scheme;
    let hovered_colors = |selected| -> Vec<Color> {
        let mut t = Tester::mount_in(
            Theme::new(
                ThemeData::light(),
                IconButton::new(labelled_icon("Favorite"))
                    .selected(selected)
                    .on_pressed(|_ctx| {}),
            ),
            icon_button_window(),
        );
        t.pump();
        let at = t.rect(&find::button("Favorite")).center();
        t.perform(&Gesture::new().pointer(Pointer::mouse(at)).build());
        t.pump();
        t.pump();
        let painted: Vec<Color> = t
            .frame()
            .draw_list()
            .iter()
            .filter_map(|command| match &command.op {
                DrawOp::Rect { paint, .. }
                | DrawOp::RRect { paint, .. }
                | DrawOp::Circle { paint, .. }
                | DrawOp::Path { paint, .. } => Some(paint.color),
                _ => None,
            })
            .collect();
        t.finish();
        painted
    };
    let selected = hovered_colors(true);
    assert!(
        selected.contains(&colors.primary.with_opacity(0.08)),
        "{selected:?}"
    );
    let unselected = hovered_colors(false);
    assert!(
        unselected.contains(&colors.on_surface_variant.with_opacity(0.08)),
        "{unselected:?}"
    );
}

/// A labelled icon names the button it sits in: an `IconButton`, a floating
/// action button and an `ElevatedButton` over a labelled `Icon` are each one
/// `Button` node with the icon's label and no child node, and a click on it
/// presses the button, as Flutter's `Icon` (a label with no image flag)
/// does under its button.
///
/// Red-check: give the icon's `Semantics` the `Image` role again (each
/// button is a nameless node over an `Image` node).
pub fn a_labelled_icon_names_the_button_it_sits_in() {
    use flui_material::{ElevatedButton, FloatingActionButton};
    use flui_protocol::act::ActParams;
    use flui_protocol::client::Connection as _;
    use flui_protocol::method::SemanticsAct;
    use flui_sdk::widgets::IconData;
    use std::cell::Cell;

    type Press = Rc<Cell<u32>>;
    type Build = fn(Press) -> BoxedView;
    let cases: [(&str, Build); 3] = [
        ("IconButton", |pressed| {
            IconButton::new(Icon::new(IconData::new(0xE145)).semantic_label("Add"))
                .on_pressed(move |_ctx| pressed.set(pressed.get() + 1))
                .boxed()
        }),
        ("FloatingActionButton", |pressed| {
            FloatingActionButton::new()
                .child(Icon::new(IconData::new(0xE145)).semantic_label("Add"))
                .on_pressed(move |_ctx| pressed.set(pressed.get() + 1))
                .boxed()
        }),
        ("ElevatedButton", |pressed| {
            ElevatedButton::new(Icon::new(IconData::new(0xE145)).semantic_label("Add"))
                .on_pressed(move |_ctx| pressed.set(pressed.get() + 1))
                .boxed()
        }),
    ];
    for (name, button) in cases {
        let pressed: Press = Rc::new(Cell::new(0));
        let mut t = Tester::mount_in(
            Theme::new(ThemeData::light(), button(Rc::clone(&pressed))),
            TestWindow::new(WindowSpec::new(80, 56)),
        );
        let add = find::text("Add");
        let node = t.read(&add);
        let tree = t.snapshot();
        let shown = outline(&tree.roots);
        assert_eq!(node.role, Role::Button, "{name}:\n{shown}");
        assert!(
            children_of(&tree, node.id).is_some_and(<[_]>::is_empty),
            "{name}:\n{shown}"
        );
        t.connection_mut()
            .call::<SemanticsAct>(ActParams::new(add.locator().clone(), ActionName::Invoke))
            .unwrap_or_else(|error| panic!("{name}: the button takes a click: {error:?}"));
        t.pump();
        assert_eq!(pressed.get(), 1, "{name}: a click on the node presses it");
        t.finish();
    }
}
