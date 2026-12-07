### Changed

- `flui-engine`: recycle `DrawSegment`, `Box<DrawSegment>`, `BufferPool`, clip mask textures, and gradient stop textures across frames, and replace per-size uniform buckets with a single 256-byte-aligned uniform ring (`UniformPool`) so warm UI frames allocate zero CPU bytes and zero GPU objects.
- `flui-engine`: deduplicate per-segment SDF clips into `@group(2)` `ClipTable` (`record/clip_table.rs`), shrinking `RectInstance` (160 B to 80 B), `CircleInstance` (144 B to 64 B), and `GlyphInstance` (160 B to 80 B), and mark per-instance shader varyings `@interpolate(flat)`.
- `flui-engine`: size `OpacityLayer` and `AdvancedShape` offscreens to the integer intersection of layer bounds and parent attachment, and cache samplers and bind-group layouts on `ModePipeline` and `GammaPipeline`.
- `flui-engine`: add a painter's-order Early-Z pass (`replay/early_z.rs`) with compact GPU instances (`CompactOpaqueRectInstance` 36 B, `CompactRoundedRectInstance` 52 B, `CompactCircleInstance` 32 B, `CompactGlyphInstance` 48 B) and non-interleaving `LinearGradient` batching.
- `flui-engine`: add O(1) pointer-keyed `PathCache` lookup, batched `GlyphAtlas` dirty-rect uploads with hot/cold `slot` split, bilinear tap-paired and downsampled Gaussian blur, single-pass `ExternalImage`/`CachedImage` batching, and direct 2x SSAA compositing for tile-safe blend modes.
- `flui-engine`: `FramePainter::draw_paragraph` now borrows `&ShapedParagraph` instead of taking `Arc<ShapedParagraph>`.
- `flui-painting`: move `RRect`, `ClipRRect`, `ClipRSuperellipse`, `ImageNineSlice`, `Texture`, `Vertices`, and `Atlas` data into `StoredPayload` (`DrawOp` shrunk from 112 B to <= 64 B, `RecordedOp` from 120 B to <= 72 B) and cache `ctm_finite` on `Canvas`.

### Fixed

- `flui-painting`: back `DisplayList`'s identity transform reference with a `static` item so `std::ptr::eq` holds across codegen units in release builds.
