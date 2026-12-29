### Added

- `Material::shadow_color` (a colour or a `PaintValue`), `shadow_color` on `AppBar`, `SliverAppBar`, `Card`, `Dialog`, `NavigationBar` and `Drawer`, `ButtonStyle::shadow_color` by state, and `shadow_color` in `AppBarThemeData`, `CardThemeData`, `DialogThemeData` and `NavigationBarThemeData`: the colour of the shadow an elevated surface casts, the widget's before its component theme's.

### Changed

- The shadow of a Material surface is `ColorScheme::shadow` of the theme instead of a fixed black, and an elevated `AppBar`, `Dialog`, `NavigationBar`, `Drawer`, `OutlinedButton`, `TextButton` or `IconButton` casts none unless its `shadow_color` names one, as Material 3 has it. A `RenderPhysicalModel` or `RenderPhysicalShape` with a transparent shadow records no shadow.
