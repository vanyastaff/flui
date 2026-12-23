### Changed

- **`flui-engine`**: the pipelines a first frame waits for are built on up to eight threads, and those
  built behind the frames on up to four, where one thread built them one after another. Each pipeline's
  creation is a `tracing` debug event with its label and its time
  ([ADR-0456](/docs/adr/ADR-0456-off-frame-pipeline-warmup-folds-dual-source-blends-and-retains-precompiled-programs.md)).

### Fixed

- **`flui-engine`**: a window closed, or a device rebuilt, while its pipelines are built waits for the builds
  under way and not for the whole first set.
