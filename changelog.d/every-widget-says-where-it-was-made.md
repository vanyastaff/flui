### Added

- **`flui-widgets`, `flui-material`, `flui-cupertino`, `flui-view`**: every view these crates export records the line that made it, `flui-material` and `flui-cupertino` for the first time. The inspector shows it as `created_at`, `flui perf views` names it, and an error leads to it.
- **`flui-view`**: `View::declared_at` answers the line a view's type is written on, its derive or its `impl_…_view!`; the inspector shows it as `declared_at`. It leads to the code of a view built by struct literal, which has no `created_at`.
- **`flui-view`**: `impl_inherited_view!`, `impl_parent_data_view!`, `impl_animated_view!` and `impl_proxy_view!` take `site = field`, as `impl_render_view!` does.
- **`flui-testing`**: `scenario::InspectValue`, the type of a field in what `Tester::inspect_widget_tree` answers.

### Changed

- **`flui-foundation`**: `CreationSite` has no `Default`, so a view with a site and a derived `Default` does not compile: the value would not say where it was made. Write `#[track_caller] fn default() -> Self`. `CreationSite::here` is a `const fn`.
