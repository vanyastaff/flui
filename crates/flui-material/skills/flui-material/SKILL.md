---
name: flui-material
description: Build a FLUI application with Material Design 3 widgets from flui-material, with MaterialApp, ThemeData, Scaffold, AppBar, the button family, TextField, ListTile, NavigationBar and dialogs. Use when a FLUI application enables the `material` feature or imports flui::material.
---

# Material Design in FLUI

`flui-material` is FLUI's Material Design 3 catalog. An application enables it with the
`material` feature of `flui` and imports it from `flui::material`.

## The shell

```rust
use flui::material::{MaterialApp, ThemeData, ThemeMode};

flui::run_app(
    MaterialApp::new(HomePage)
        .theme(ThemeData::light())
        .dark_theme(ThemeData::dark())
        .theme_mode(ThemeMode::System),
)
```

`MaterialApp::router(Router::new(..))` takes a router instead of one home page.

## Widgets

- Page: `Scaffold::new().app_bar(AppBar::new().title(..)).body(..)`, with
  `floating_action_button`, `bottom_navigation_bar` and `drawer`.
- Buttons: `ElevatedButton`, `FilledButton`, `OutlinedButton`, `TextButton`, `IconButton`,
  `FloatingActionButton`, each `::new(child).on_pressed(|ctx| ..)`. A button without
  `on_pressed` is disabled.
- Input: `TextField::new(controller)` with an `InputDecoration`; the
  `TextEditingController` is created in `create_state`.
- Lists and surfaces: `ListTile`, `Card`, `Chip`, `Divider`, `NavigationBar`, tabs.
- Dialogs: `show_dialog(&page, |ctx| AlertDialog::new()..)`, the `PageHandle` resolved in `build`;
  for a barrier of your own, a `PopupRoute` around `SafeArea::new(dialog)` pushed with
  `PageHandle::push_popup`.

## Rules

- Colours and text styles come from `Theme::of(ctx)` (`color_scheme`, `text_theme`), not
  from literals, so the light and dark themes both work.
- An `IconButton` has no text: give it a `Semantics::label`, or a test and a screen reader
  cannot name it.
- The widget's own documentation lists what it does not do yet; read it before working
  around a missing feature.
