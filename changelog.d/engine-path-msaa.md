### Changed

- 2D content targets (`FramePainter` root, `OpacityLayer`, `Filter` content, `AdvancedShape` foreground, and live 2D surfaces of 3D scenes) now draw at 4x MSAA and resolve into their single-sample image (ADR-0454). Every path fill, stroke, dash, hairline, and tessellated shape edge in all 29 blend modes is antialiased in its content pass with zero extra passes per path.
- Sub-pixel strokes (`0 < device_width < 1`) widen to 1 device pixel with alpha modulated by device width on `Absorbing`, `Saturating`, and `Advanced` modes (ADR-0454 §5).
- `Error::ContentFormatNotMultisampled { format }` is returned at surface configuration when a content format lacks `MULTISAMPLE_X4 | MULTISAMPLE_RESOLVE`.

### Removed

- Deleted the 2x supersampled path tile (`replay/ssaa.rs`, `DrawItem::SsaaPath`, `SsaaPathOp`, `SsaaDownsamplePipeline`, `is_ssaa_eligible`, `is_tile_safe_for_ssaa`) and `PipelineKey::MSAA_4X` / `MSAA_8X` in favour of `Samples::{One, Four}` (ADR-0454 §1, §7).
