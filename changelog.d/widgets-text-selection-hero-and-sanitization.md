### Added

- **flui-widgets**: Added `TextEditingController::is_empty` and `TextEditingController::text_len` to query text emptiness and byte length without cloning the buffer, used by `TextField` and `SelectAllTextAction`.

### Fixed

- **flui-widgets**: Returned pointer-equal `Rc<dyn Listenable>` handles from `TextEditingController::listenable`, avoided cloning the reported `EditableTextStore` snapshot when unchanged or unobserved, gated `HeroController` diagnostic recordings behind `test`/`testing` (retiring production manifests under `FirstPanic` containment), replaced quadratic `SelectionModel` `highlight`/`reading_order` scans with indexed lookups and pre-sized `joined`, invalidated cached `ListView`/`GridView` child wrappers when `repaint_boundaries` or `focusable` changes, and reset `Viewport` `cache_extent` to the default `(250.0, Pixel)` when `None`.
- **flui-material**: Sanitized negative and non-finite inputs in `SliverAppBar` extent calculation and `DataTable` style resolution (`horizontal_margin`, `checkbox_horizontal_margin`, `column_spacing`, `divider_thickness`).
- **flui-cupertino**: Returned pointer-equal `Rc<dyn Listenable>` handles from `CupertinoTabScaffold::listenable` and tracked per-scaffold `BuildPhase` binding tokens on `CupertinoTabController` so swapping or disposing a scaffold unbinds only its own guard.
