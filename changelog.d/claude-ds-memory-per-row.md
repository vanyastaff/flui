### Changed

- **`flui-material`**: a determinate `LinearProgressIndicator` makes no animation controller,
  curves or bar tracks until it first turns indeterminate, so a table that shows one per row keeps
  about 3.9 kB less per row.
- **`flui-painting`**: a `TextPainter` holds the buffers it keeps for its next layout behind a
  pointer made at its first invalidation; a painter laid out once takes about 620 bytes less, and
  every `RenderParagraph` with it.

### Fixed

- **`flui-testing`**: `heap::sites` names the line that asked for an allocation on Windows, where
  it named the shim `#[global_allocator]` generates, and each `AllocationSite` reports the
  allocations and bytes still live when the profile is written (`live_blocks`, `live_bytes`).
