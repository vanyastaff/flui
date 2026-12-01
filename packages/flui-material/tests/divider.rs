//! `Divider` mounted in a window: the theme cascade reaches the decorated line it composes, not
//! just `resolve_style` computed in isolation.

use flui_material::{Divider, DividerThemeData, Theme, ThemeData};
use flui_objects::RenderContainer;
use flui_sdk::geometry::Size;
use flui_sdk::painting::styling::Color;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find};

/// A widget-level `.color(...)` override wins over a configured
/// `divider_theme.color` — the standard widget → theme → default cascade.
pub fn widget_color_override_wins_over_the_divider_theme() {
    let mut theme = ThemeData::light();
    theme.divider_theme = Some(DividerThemeData {
        color: Some(Color::rgb(1, 1, 1)),
        ..Default::default()
    });
    let widget_color = Color::rgb(9, 9, 9);

    let mut t = Tester::mount_in(
        Constrain::loose(Size::new(400.0, 400.0))
            .child(Theme::new(theme, Divider::new().color(widget_color))),
        TestWindow::new(WindowSpec::new(400, 400)),
    );

    let filled = t
        .frame()
        .read::<RenderContainer, Option<Color>>(&find::root(), |line| {
            line.decoration().and_then(|decoration| decoration.color)
        })
        .expect("Divider must compose one decorated (filled) line");
    assert_eq!(
        filled,
        Some(widget_color),
        "an explicit Divider::color override must win over divider_theme.color"
    );
    t.finish();
}
