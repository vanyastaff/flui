### Fixed

- **`flui-engine`**: a rounded clip is cut at its own corners where a draw is clipped by its
  per-draw slot alone, which is in a frame of several clipped cards and around a draw the clip
  contains. A rounded rectangle with an elliptical corner was cut there as a circle of the
  longer radius, a corner wider than half the shorter side at that half, and a rounded
  superellipse with an elliptical corner at the average of the corner's two radii. A rounded
  clip without area, in a frame of several, left a row of its draw
  ([ADR-0427](/docs/adr/ADR-0427-a-rounded-box-and-its-concentric-border-are-one-analytic-instance-and-early-z-reorders-runs-that-do-not-overlap.md)
  §3).
