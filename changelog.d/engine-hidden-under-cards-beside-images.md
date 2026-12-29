### Changed

- **`flui-engine`**: what opaque boxes, cards and dialogs cover is no longer shaded on a page that also
  holds images, icons and other filled paths, arcs, radial and sweep gradients or turned boxes and text.
  One such draw used to turn hiding off for everything drawn with it
  ([ADR-0427](/docs/adr/ADR-0427-a-rounded-box-and-its-concentric-border-are-one-analytic-instance-and-early-z-reorders-runs-that-do-not-overlap.md) §3).
