### Added

- **`flui-testing`**: each `heap::sites::AllocationSite` reports the allocations and bytes still
  live when the profile is written (`live_blocks`, `live_bytes`), and `AllocationSites` lists the
  sites that hold most bytes after those that allocated most.

### Changed

- **`flui-material`**: a determinate `LinearProgressIndicator` makes no animation controller,
  curves or bar tracks until it first turns indeterminate, so a table that shows one per row keeps
  about 3.9 kB less per row.
- **`flui-painting`**: a `TextPainter` holds room for one layout: an invalidation leaves the
  layout's buffers in that slot for the next layout to reshape into, where they used to move into a
  second inline slot. A painter takes about 620 bytes less, and every `RenderParagraph` with it.

### Fixed

- **`flui-testing`**: `heap::sites` names the line that asked for an allocation on Windows, where
  it named the shim `#[global_allocator]` generates.
