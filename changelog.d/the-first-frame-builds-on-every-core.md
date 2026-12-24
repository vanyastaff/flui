### Changed

- **`flui-engine`**: a window's first frame waits only for the pipelines it draws with, where it waited for
  23 of them whatever it drew. A device keeps one table of its shader modules, layouts and pipelines, so
  the frame and the up to eight threads that build ahead of it make each pipeline once between them, and
  formats with equal pipelines share them. The threads build the likely pipelines of a window first and end
  when none is left. Each pipeline's creation is a `tracing` debug event with its label and its time
  ([ADR-0513](/docs/adr/ADR-0513-a-pipeline-is-built-once-a-device-by-whoever-needs-it-first-and-found-in-one-table.md)).

### Fixed

- **`flui-engine`**: a window closed, or a device rebuilt, while its pipelines are built waits for the builds
  under way alone, and a pipeline the device refused is asked for again.
