### Changed

- **`flui-engine`**: a letter of ordinary text is 28 bytes in a recording and on the way to the graphics card, where it was 80
  (40 in the early-Z pass, where it was 60), so a list that scrolls by its kept rows takes about half the processor time of the engine.
  Text that is turned or scaled or in a gradient keeps the longer form in a list of its own,
  and gradient texts among plain ones cost one draw more
  ([ADR-0427](/docs/adr/ADR-0427-a-rounded-box-and-its-concentric-border-are-one-analytic-instance-and-early-z-reorders-runs-that-do-not-overlap.md) §3,
  [ADR-0509](/docs/adr/ADR-0509-a-text-is-filled-with-a-colour-or-a-gradient-and-the-glyph-pipeline-draws-both.md) §5).
