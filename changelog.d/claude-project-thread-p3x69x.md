### Added

- **`flui-testing`**: a `check` run with `FLUI_PERF_OUT` set writes `<scenario>.check` beside each
  scenario's record, the differences the check fails on and an empty file when it passes
  ([ADR-0572](/docs/adr/ADR-0572-the-perf-baselines-are-held-over-main-every-night-and-a-miss-names-its-commit.md)).
- `tools/perf-culprit.sh` names the first commit at which a perf scenario misses its baseline file.
- **`flui-cli`**: `flui check` explores the app of a project for a short time and prints one report:
  a score from 0 to 100, the failures with the steps that reach them, the steps whose frames ran
  late with the view that took the time, the views that build because their parent did and are never skipped,
  and the defects of each screen. `--min-score` fails a script under a score, `--json` gives the
  report as one `check.report` event.
- **`flui-driver`**: `Explore::see_each_step` shows a caller the app after the start of each run
  and after every step the run goes on from, for what it measures there.

### Changed

- `perf.yml` holds the perf baseline files over `main` every night as well as on request, and a
  miss keeps the issue "Perf counts moved on main" open with what moved, the largest move first, and
  the commits found.

### Fixed

- **`flui-cli`**: `flui run` and `flui drive explore` build an example or a binary
  that names `required-features`, with those features on, where cargo refused the target.
