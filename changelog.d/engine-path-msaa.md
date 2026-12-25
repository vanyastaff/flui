### Changed

- A 2D pass that draws a tessellated edge (a path fill, stroke, dash or hairline, a non-`SrcOver` shape, a gradient over a mesh) draws at four samples and resolves into its target's image; a pass with no such edge draws at one sample (ADR-0454). Every tessellated edge in all 29 blend modes is antialiased in its content pass, and a `SrcOver` path adds no pass.

### Removed

- Deleted the 2x supersampled path tile (`replay/ssaa.rs`, `DrawItem::SsaaPath`, `SsaaPathOp`, `SsaaDownsamplePipeline`, `is_ssaa_eligible`, `is_tile_safe_for_ssaa`) and `PipelineKey::MSAA_4X` / `MSAA_8X`; a pipeline is found by its key and the `Samples::{One, Four}` of its pass (ADR-0454 §1, §7).
