### Changed

- **`flui-engine`**: an opaque rounded card, dialog, menu or circle hides what lies under its inside, its own
  shadow included, before a pixel of it is shaded, as an opaque rectangle did. A strip along its
  sides under a third of the corner's radius wide, a box a rounded clip may cut and one under
  1024 pixels hide nothing
  ([ADR-0427](/docs/adr/ADR-0427-a-rounded-box-and-its-concentric-border-are-one-analytic-instance-and-early-z-reorders-runs-that-do-not-overlap.md) §3).
