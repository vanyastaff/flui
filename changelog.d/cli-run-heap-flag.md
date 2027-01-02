### Added

- `flui-cli`: add `flui run --heap` to enable FLUI's `heap-count` global allocator across desktop, web, Android, and iOS runs so `flui inspect`, `perf.read`, and `perf.explain` record live Rust heap bytes without editing the application manifest (ADR-0603 §3).
