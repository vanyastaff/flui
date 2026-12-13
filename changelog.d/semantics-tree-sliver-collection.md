### Added

- `flui-semantics`: `SemanticsCollectionKind::Tree` maps to `SemanticsRole::Tree`, and the development agent's outline now carries `level` on `Role::TreeItem` nodes in addition to `Role::Heading`.

### Fixed

- `flui-objects`, `flui-rendering`, `flui-widgets`: `RenderTreeSliver` and `TreeSliver` now publish a `Tree` collection whose members are the visible rows, each row publishes its sibling count as `size_of_set`, and `reconcile_collections` preserves per-item set sizes without withholding the enclosing tree's total.
