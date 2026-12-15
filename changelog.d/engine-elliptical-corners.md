### Fixed

- **`flui-engine`**: a solid fill of a rounded rectangle whose corners are elliptical, from
  `Canvas::draw_rrect` or a `Path::from_rrect` whose radii fit its box, is drawn with each corner
  the ellipse it is, under any transform, instead of the circle of its longer radius; a circular
  corner longer than half the shorter side is drawn as `RRect::contains` reads it, no longer cut
  to half that side
  ([ADR-0427](/docs/adr/ADR-0427-a-rounded-box-and-its-concentric-border-are-one-analytic-instance-and-early-z-reorders-runs-that-do-not-overlap.md)).
