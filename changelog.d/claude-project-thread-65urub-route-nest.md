### Added

- **`flui-widgets`**: `#[derive(Routable)]` composes a child route type below a prefix: a
  `#[nest("/settings")]` variant holds one `Nested<C>` field, prints the prefix and joins the
  child's path, and parses a location under the prefix by handing the rest of it to `C`, read in
  place, so a nested parse of unit variants allocates nothing, escaped and non-ASCII segments
  included. `From<C>` builds a variant with no prefix parameter when no other `#[nest]` variant
  holds a child type of the same name
  ([ADR-0443](/docs/adr/ADR-0443-a-nested-router-is-a-run-of-one-typed-stack-a-guard-decides-an-edit-before-it-commits-and-a-pops-result-is-typed-by-its-route.md) §1).
- **`flui-view`**: `RoutePathRef`, a location borrowed from a `RoutePath`, with
  `RoutePathRef::suffix_after`; `RouteSegment`, one segment as the location spells it, compared
  with `decodes_to` and read with `decoded`; and `RoutePath::join_path`.

### Changed

- **`flui-widgets`**: a tuple variant of a route type is refused unless it is `#[nest]`, and the
  refusal names the `#[nest]` form.
