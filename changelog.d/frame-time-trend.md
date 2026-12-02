### Added

- `flui perf record <file> --scenario <name>` measures a running app's frame times from its start
  until Enter or the end of input, beside a `flui mcp` that drives the app, and appends the
  window's `perf.stop` report to a records file.
- `flui perf trend <file> --history <dir>` judges each record's 90th-percentile frame time against
  the 95th percentile of the same scenario's last 30 earlier runs on the same platform, prints the
  table, and warns for a slower scenario; it never fails on a frame time. The nightly desktop runs
  record and judge the acceptance application's Settings page opening and closing.
