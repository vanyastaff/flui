### Fixed

- **`flui-engine`**: prevented a self-deadlock when `DeviceDomain::mark_lost` runs from `device_lost_callback` during queue submission, and allowed already-admitted submissions to drain while the domain is closing.
- **`flui-engine`**: gated `RasterExecutor::service` against resizing or consuming frames while a `Restore` is queued, prevented stale `Restore` completions from overwriting a newer `Restoring` state, and announced settlements for refused `Attach` slots.
- **`flui-engine`**: cleared `SurfaceBlitter` cached intermediate bind groups on slot `detach`, `release`, and `Hidden` visibility, and stopped a successfully acquired frame from reconfiguring its surface for an earlier suboptimal frame that never presented.
- **`flui-engine`**: normalized `RSuperellipse` clip radii, preserved empty `ColorFilter`/`ImageFilter` layers that modify transparent black, fixed `DrawOp::Color`/`DrawOp::Paint` under non-identity transforms, and accounted for `attachment_origin` in destination-copy budget admission.
- **`flui-engine`**: uploaded bounded dirty sub-rectangles from `GlyphAtlas` instead of full-width bands, checked Early-Z depth admission before uploading gradient stops or vertex buffers, and shrank oversized `UniformPool` rings after sustained low usage.
