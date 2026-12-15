### Fixed

- **`flui-engine`**: a rounded clip is cut at its own corners where a draw is clipped by its
  per-draw slot alone. In a frame of several clipped cards a rounded rectangle with an elliptical
  corner was cut as a circle of the longer radius, and a corner wider than half the shorter side
  at that half. Around a draw the clip contains, the same, and a rounded superellipse with an
  elliptical corner was cut at the average of the corner's two radii
  ([ADR-0427](/docs/adr/ADR-0427-a-rounded-box-and-its-concentric-border-are-one-analytic-instance-and-early-z-reorders-runs-that-do-not-overlap.md)
  §3).
