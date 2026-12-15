### Fixed

- **`flui-engine`**: a rounded clip with an elliptical corner, or a corner wider than half its
  shorter side, is cut at its own corners in a frame of several clipped cards and around a draw
  the clip contains. It was cut as a circle of the longer radius, and a rounded superellipse at
  the average of each corner's two radii
  ([ADR-0427](/docs/adr/ADR-0427-a-rounded-box-and-its-concentric-border-are-one-analytic-instance-and-early-z-reorders-runs-that-do-not-overlap.md)
  §3).
