### Added

- `flui_testing::perf::{Baselines, Held, BLESS_COMMAND}`: one holder for every perf target's
  baseline files (ADR-0396). A work counter equals its file, a cost counter (`alloc` or `bytes`
  in its name) stays at or under it, and a file no scenario holds fails.

### Changed

- `perf.yml`, a workflow run nightly over main and on request, checks the perf baseline files of flui-rendering,
  flui-view, flui-widgets, flui-material, flui-cupertino and the facade (the acceptance
  application's start, idle frame and the steps a user takes from Home): `perf-counts` their
  work and heap lines (`FLUI_PERF_BASELINE=check`), `perf-gates` their `instructions` lines,
  counted under callgrind. `flui_testing::perf::BLESS_COMMAND` is the command that blesses the
  files, and names the features they are counted with; `flui/serde`, which the acceptance
  application's session document needs, is one of them.

### Removed

- `flui_testing::control_cost::held_to_baseline`: the catalogs' perf targets hold their costs
  through `flui_testing::perf::Baselines`, which holds their element and render-node counts
  exactly instead of as ceilings.
