### Added

- **`flui-foundation`**: `GpuWork::multisample_passes`, `sample_downgrades` and `texture_creations`, which `flui-runtime`'s frame event and `flui-devtools`' timeline and telemetry carry (ADR-0454 §3).

### Changed

- **`flui-engine`**: a stroke thinner than a pixel along both device axes (`|M (w, 0)|` and `|M (0, w)|`) in an `Absorbing`, `Saturating` or `Advanced` mode draws at the hairline's width with its alpha scaled by the mean of the two lengths; a wider stroke, and every `Replacing` or `Masking` stroke, keeps its true width (ADR-0454 §5).
- **`flui-engine`**: a pass that cannot take four samples (its format lacks `MULTISAMPLE_X4` and resolve, a view-only target asked to load, an attachment past the 192 MiB cache) draws at one sample and counts a downgrade, instead of a surface configuration failing with `Error::ContentFormatNotMultisampled`, which is removed (ADR-0454 §3).
