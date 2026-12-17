### Added

- **`flui-foundation`**: `GpuWork::multisample_passes`, `sample_downgrades` and `texture_creations`, which `flui-runtime`'s frame event, `flui-engine`'s frame-submitted trace and `flui-devtools`' timeline and telemetry carry (ADR-0454 §3).

### Changed

- **`flui-engine`**: a tessellated stroke thinner than a pixel along both device axes (`|M (w, 0)|` and `|M (0, w)|`) in an `Absorbing`, `Saturating` or `Advanced` mode, whether a path, a line or a stroked rectangle, rounded rectangle, circle, oval or arc, draws at the hairline's width with its alpha scaled by the mean of the two lengths, a gradient's stops included; a wider stroke, and every `Replacing` or `Masking` stroke, keeps its true width (ADR-0454 §5).
- **`flui-engine`**: a pass that cannot take four samples (its format lacks `MULTISAMPLE_X4` and resolve, a view-only target asked to load, an attachment past the 192 MiB cache) draws at one sample and counts a downgrade, instead of a surface configuration failing with `Error::ContentFormatNotMultisampled`, which is removed. A prepared budget that refuses the scratch a loading pass is seeded from refuses the frame, as for every prepared resource (ADR-0454 §3).

### Fixed

- **`flui-engine`**: a shape in an advanced blend mode composites every pixel its edge touches; an edge pixel whose centre lay outside the shape's bounds kept the backdrop.
- **`flui-engine`**: a colour or mask glyph scaled from its canonical bitmap (text larger than 64 device px, or under a rotation or skew) fades into the transparent gutter of its atlas slot, so its edge is the same in a one-sample pass as beside a path; before, the quad ended at the bitmap's edge, which a one-sample pass cut on a whole pixel (ADR-0454 §6).
