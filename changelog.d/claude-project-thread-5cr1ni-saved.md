### Added

- **`flui inspect`**: "Save" writes the time line that was recorded to a file, and `flui inspect --profile FILE`
  shows it with no app running. `ui.perfetto.dev` opens the same file
  ([ADR-0625](/docs/adr/ADR-0625-a-saved-time-line-is-a-chrome-trace-the-driver-writes-and-reads-back-as-it-was.md)).
- **`flui-driver`**: `time_line::TimeLine::to_file` and `TimeLine::open`.
