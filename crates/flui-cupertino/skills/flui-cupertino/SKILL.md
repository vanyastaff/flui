---
name: flui-cupertino
description: Build a FLUI application in the iOS style with flui-cupertino, with CupertinoApp, CupertinoThemeData, CupertinoPageScaffold, CupertinoNavigationBar, CupertinoButton and CupertinoTabScaffold. Use when a FLUI application enables the `cupertino` feature or imports flui::cupertino.
---

# The iOS style in FLUI

`flui-cupertino` is FLUI's Cupertino catalog. An application enables it with the `cupertino`
feature of `flui` and imports it from `flui::cupertino`.

## The shell

```rust
use flui::cupertino::{CupertinoApp, CupertinoThemeData};

flui::run_app(CupertinoApp::new(HomePage).theme(CupertinoThemeData::default()))
```

`CupertinoApp::router(Router::new(..))` takes a router instead of one home page; its routes
slide in with the iOS parallax transition.

## Widgets

- Page: `CupertinoPageScaffold::new(child)` with a `CupertinoNavigationBar`.
- Tabs: `CupertinoTabScaffold` with a `CupertinoTabBar`.
- Buttons: `CupertinoButton::new(child).on_pressed(|ctx| ..)`. A button without
  `on_pressed` is disabled.
- Progress: `CupertinoActivityIndicator`; paging dots: `CupertinoPageControl`.

## Rules

- Colours come from `CupertinoTheme::of(ctx)` and `CupertinoColors`, which resolve for light
  and dark mode and the elevated interface level; do not hard-code them.
- A button that shows only an icon gets a `Semantics::label`, or a test and VoiceOver cannot
  name it.
- The widget's own documentation lists what it does not do yet; read it before working
  around a missing feature.
