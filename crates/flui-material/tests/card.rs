//! `Card` mounted in a window: the composed [`Material`](flui_material::Material)
//! (`RenderPhysicalModel`) it produces takes its color and elevation from the theme's card slot,
//! proving `_CardDefaultsM3` reaches paint configuration rather than just being computed in
//! isolation.

use flui_material::{Card, CardThemeData, Theme, ThemeData};
use flui_objects::RenderPhysicalModel;
use flui_rendering::layout::Mounted;
use flui_sdk::painting::styling::Color;
use flui_sdk::widgets::ColoredBox;
use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find};

/// The middle cascade tier, proven end to end: a `ThemeData.card_theme` with
/// custom `color`/`elevation` reaches the mounted `Material`, per field —
/// an unset `shape` on the same theme slot must still fall through to the
/// M3 default independently (proven via `card.rs`'s own unit tests; this
/// mount only needs to prove the theme tier is reachable at all).
pub fn card_theme_slot_reaches_the_mounted_materials_color_and_elevation() {
    let themed_color = Color::rgb(77, 88, 99);
    let mut theme = ThemeData::light();
    theme.card_theme = Some(CardThemeData {
        color: Some(themed_color),
        elevation: Some(15.0),
        ..Default::default()
    });

    let mut t = Tester::mount_in(
        Theme::new(
            theme,
            Card::new().child(ColoredBox::new(Color::rgb(1, 2, 3))),
        ),
        TestWindow::new(WindowSpec::new(200, 200)),
    );

    let (color, elevation) = t
        .frame()
        .read::<Mounted<RenderPhysicalModel>, (Color, f64)>(&find::root(), |material| {
            let material = material.configuration();
            (material.color(), material.elevation())
        })
        .expect("Card must compose one Material surface");
    assert_eq!(
        color, themed_color,
        "a configured card_theme.color must reach the mounted Material",
    );
    assert_eq!(elevation, 15.0);
    t.finish();
}
