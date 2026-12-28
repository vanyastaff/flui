### Changed

- **`flui-engine`**: the depth the opaque boxes of a page are tested against holds no memory on a tile-based GPU
  ([ADR-0542](/docs/adr/ADR-0542-a-3d-scenes-passes-are-planned-from-what-it-holds-and-what-one-pass-alone-touches-has-no-memory.md)).
  `MemoryHolderKind::PassAttachments` counts it with the other attachments one pass alone touches.

### Fixed

- **`flui-engine`**: a path or a stroke draws in a browser whose WebGPU has no transient attachments, Safari among them
  ([#4619](https://github.com/vanyastaff/flui/issues/4619)).
