### Added

- **`flui-testing`**: a `check` run with `FLUI_PERF_OUT` set writes `<scenario>.check` beside each
  scenario's record, the differences the check fails on and an empty file when it passes
  ([ADR-0572](/docs/adr/ADR-0572-the-perf-baselines-are-held-over-main-every-night-and-a-miss-names-its-commit.md)).
- `tools/perf-culprit.sh` names the first commit at which a perf scenario misses its baseline file.

### Changed

- `perf.yml` holds the perf baseline files over `main` every night as well as on request, and a
  miss keeps the issue "Perf counts moved on main" open with the commits found.
