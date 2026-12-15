### Fixed

- **`flui-engine`**: gradient (`Linear`, `Radial`, `Sweep`), `ImageShader`, and `FragmentProgram`
  fills of a rounded rectangle draw each elliptical corner as an exact ellipse instead of the
  circle of its longer radius; `clip_rrect` with elliptical or wide corners uses the analytic SDF
  clip slot (`RRECT_ELLIPTICAL`) with zero offscreen clip mask passes
  ([ADR-0427](/docs/adr/ADR-0427-a-rounded-box-and-its-concentric-border-are-one-analytic-instance-and-early-z-reorders-runs-that-do-not-overlap.md)).
