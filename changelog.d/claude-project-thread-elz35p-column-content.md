### Added

- **`flui-objects`**: `RenderTable::set_shared_content` lays the columns of several tables out by one
  `ColumnContent`, so that tables of one row each line up as one table
  ([ADR-0538](/docs/adr/ADR-0538-a-tables-rows-are-lazy-children-of-its-page-and-its-columns-share-one-measured-content.md)
  §3).

### Removed

- **`flui-objects`**: `RenderTable` is no longer `Clone`: an attached one is known by its node.
