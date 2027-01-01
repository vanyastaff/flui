### Added

- **`flui-painting`**: a `goldens.toml` with a `[likeness]` table holds a frame drawn on another adapter than the
  one it names to look like its reference, where it was skipped. `pixels::Likeness` measures how alike two frames
  are: a pixel rounded to the other side of an edge does not count, a lost line, a shift by a pixel or a fade does
  ([ADR-0598](/docs/adr/ADR-0598-a-golden-drawn-on-another-adapter-is-held-to-look-alike-by-two-measures-an-edge-does-not-move.md)).

### Changed

- **`flui-painting`**: `GoldenOutcome` and `GoldenMatch` have the case `Alike`. Under `FLUI_REQUIRE_GOLDENS` a frame of
  another adapter still fails as one that cannot be verified.
- **`flui-cli`**: `flui test` counts the pictures that look alike on another adapter apart from those it could not
  verify, and `--json` tells them as `alike` in `test.goldens`.
