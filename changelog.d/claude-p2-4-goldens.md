### Added

- **`flui-painting`**: the `pixels` feature, with `pixels::compare_rgba8` and
  `try_compare_rgba8` (the per-channel metric of two RGBA8 frames and its diff image) and
  `pixels::GoldenStore`, which holds a frame against a reference PNG only on the adapter its
  `goldens.toml` names, blesses there alone, and writes the actual, expected and diff images
  of a frame that differs
  ([ADR-0400 §6](/docs/adr/ADR-0400-a-test-is-one-tester-over-a-connection-and-every-claim-has-one-instrument.md)).
- **`flui-painting`**: `testing::colrv1_gradient_font`, a generated `COLRv1` face whose `A` is
  a linear gradient, for a test that draws a colour glyph on any host.
- **`flui-engine`**: `HeadlessRenderer::adapter_info` (feature `testing`), the adapter a
  capture draws on, and a `golden` test target that holds one frame each of SDF cards, the
  blend modes, the backdrop blur, distance-field and `COLRv1` text and a PBR scene with
  weighted blended transparency against references drawn on lavapipe
  ([Engine goldens](/docs/testing.md#engine-goldens)).
