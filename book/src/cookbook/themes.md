# Themes

Flutter counterpart: `ThemeData`, `ColorScheme`, `Theme`, `Theme.of`.

The [Theming](../tutorial/theme.md) chapter roots an application in `MaterialApp` with the light
and dark baselines. A brand theme starts from one of them and assigns the fields it changes:
every field of `ThemeData` and `ColorScheme` is public. A `Theme` placed lower in the tree
overrides the theme for its subtree only.

```rust
use flui::painting::typography::TextStyle;
use flui::prelude::*;

/// The application's brand colours over the Material 3 light baseline.
fn brand_theme() -> ThemeData {
    let mut theme = ThemeData::light();
    theme.color_scheme.primary = Color::rgb(0x00, 0x6A, 0x6A);
    theme.color_scheme.on_primary = Color::rgb(0xFF, 0xFF, 0xFF);
    theme
}

/// A label in the primary colour of whichever theme is above it.
#[derive(Clone, StatelessView)]
struct Swatch {
    name: &'static str,
}

impl StatelessView for Swatch {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let scheme = Theme::color_scheme_of(ctx).unwrap_or_else(ColorScheme::light);
        Text::new(format!("{}: {}", self.name, scheme.primary.to_hex()))
            .style(TextStyle::default().with_color(scheme.primary))
    }
}

fn app() -> MaterialApp {
    // The danger zone shows the brand's error colour as its primary.
    let mut danger = brand_theme();
    danger.color_scheme.primary = danger.color_scheme.error;
    MaterialApp::new(Scaffold::new().body(Column::new((
        Swatch { name: "Brand" },
        Theme::new(danger, Swatch { name: "Danger" }),
    ))))
    .theme(brand_theme())
}
# use flui::testing::scenario::{Tester, find, matcher::exists};
# let mut t = Tester::mount(app());
# t.expect(&find::text(format!("Brand: {}", Color::rgb(0x00, 0x6A, 0x6A).to_hex())), exists());
# t.expect(&find::text(format!("Danger: {}", ColorScheme::light().error.to_hex())), exists());
```

- `Theme::color_scheme_of(ctx)` makes the view depend on the colour scheme alone: a change of the
  text theme or a component theme does not rebuild it. `Theme::of(ctx)` depends on the whole
  theme, and `Theme::text_theme_of(ctx)` on the text theme only. Flutter's `Theme.of` has only
  the whole-theme form, so every reader of the theme rebuilds on any change to it.
- The `Theme` around the danger zone wraps one subtree; the catalog's widgets inside it
  (buttons, cards, app bars) read the overridden scheme too.
- A component theme (`card_theme`, `elevated_button_theme`, `app_bar_theme`, …) changes one
  widget type across the application without touching its call sites.
- `AnimatedTheme` takes the place of `Theme` where a change of theme should animate between the
  two.
- A Cupertino application reads `CupertinoTheme` and its `CupertinoThemeData` the same way.
