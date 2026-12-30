### Changed

- **`flui-engine`**: panes of glass that lie apart, such as a bar at the top of a page and one at the bottom, read the
  page once, blur together and are drawn in one render pass, without a `BackdropGroup`
  ([ADR-0230](/docs/adr/ADR-0230-backdrop-groups.md)).
