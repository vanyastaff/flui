//! `Card` mounted in a window: the composed [`Material`](flui_material::Material)
//! (`RenderPhysicalModel`) it produces takes its color and elevation from the theme's card slot,
//! proving `_CardDefaultsM3` reaches paint configuration rather than just being computed in
//! isolation.

use flui_material::{Card, CardThemeData, Theme, ThemeData};
use flui_objects::RenderPhysicalModel;
use flui_rendering::layout::Mounted;
use flui_sdk::painting::styling::{BorderSide, BorderStyle, Color};
use flui_sdk::widgets::ColoredBox;
use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find};

/// The middle cascade tier, proven end to end: a `ThemeData.card_theme` with
/// custom `color`/`elevation` reaches the mounted `Material`, per field —
/// an unset `shape` on the same theme slot must still fall through to the
/// M3 default independently (proven via `card.rs`'s own unit tests; this
/// mount only needs to prove the theme tier is reachable at all).
#[test]
fn card_theme_slot_reaches_the_mounted_materials_color_and_elevation() {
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

/// Each variant's fill, elevation and line are those of M3's table; an outlined card's line can be
/// named, and any card given one.
#[test]
fn a_card_takes_the_look_of_its_variant() {
    let theme = ThemeData::light();
    let colors = theme.color_scheme;
    let line = BorderSide::new(colors.outline_variant, 1.0, BorderStyle::Solid);
    let named = BorderSide::new(Color::RED, 3.0, BorderStyle::Solid);
    let cases = [
        (
            Card::new(),
            colors.surface_container_low,
            1.0,
            BorderSide::NONE,
        ),
        (
            Card::filled(),
            colors.surface_container_highest,
            0.0,
            BorderSide::NONE,
        ),
        (Card::outlined(), colors.surface, 0.0, line),
        (Card::outlined().side(named), colors.surface, 0.0, named),
        (
            Card::filled().side(named),
            colors.surface_container_highest,
            0.0,
            named,
        ),
    ];
    for (card, color, elevation, side) in cases {
        let case = format!("{card:?}");
        assert_eq!(look(&theme, card), (color, elevation, side), "{case}");
    }
}

/// The theme's card comes before the defaults of each variant, and leaves an outlined card its
/// line.
#[test]
fn the_card_theme_overrides_each_variant() {
    let mut theme = ThemeData::light();
    theme.card_theme = Some(CardThemeData {
        color: Some(Color::GREEN),
        elevation: Some(2.0),
        ..CardThemeData::default()
    });
    let outline = theme.color_scheme.outline_variant;
    let line = BorderSide::new(outline, 1.0, BorderStyle::Solid);
    for (card, side) in [
        (Card::new(), BorderSide::NONE),
        (Card::filled(), BorderSide::NONE),
        (Card::outlined(), line),
    ] {
        let case = format!("{card:?}");
        assert_eq!(look(&theme, card), (Color::GREEN, 2.0, side), "{case}");
    }
}

/// The fill, the elevation and the line of `card` as it is drawn under `theme`.
fn look(theme: &ThemeData, card: Card) -> (Color, f64, BorderSide) {
    let mut t = Tester::mount(Theme::new(theme.clone(), card));
    let look = t
        .frame()
        .read::<Mounted<RenderPhysicalModel>, _>(&find::root(), |material| {
            let material = material.configuration();
            (material.color(), material.elevation(), material.side())
        })
        .expect("a card is one surface");
    t.finish();
    look
}
