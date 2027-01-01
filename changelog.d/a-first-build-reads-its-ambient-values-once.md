### Added

- **`flui-rendering`**: `PipelineCell::release_render_object` lends a render object for its last
  hook and removes its subtree, in one call.

### Changed

- **`flui-view`, `flui-widgets`**: a page of many rows is built and removed for less. Over the
  dashboard of 1000 orders, mounting takes 11 % fewer instructions and removal 12 % fewer: a first
  build records what it reads without the bookkeeping of a rebuild, a scope that many rows share
  answers from one table, and a text reads its direction and its language in one lookup.
