### Added

- `BoxDecoration::directional()` in `flui-painting` makes a decoration whose border, corners, gradient and image may follow the text direction: `border`, `border_radius`, `gradient` and `image` take a part of either kind. `resolve` gives it physical sides, and nothing paints it before that. The new types are `Sides` with its frames `Physical` and `Logical`, `BorderGeometry`, `BorderRadiusGeometry` and `DecorationGeometry` (ADR-0579).

### Changed

- `DecoratedBox::new`, `DecoratedSliver::new`, `Container::decoration`, `TableRow::decoration` and `MenuStyle::surface` in `flui-widgets`, and `DataTable::decoration` in `flui-material`, take a decoration of either frame and resolve one that follows the text by the `Directionality` around them.
- `DataTableThemeData::decoration` in `flui-material` is an `Option<DecorationGeometry>`: a `BoxDecoration` in it needs `.into()`.
