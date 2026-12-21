### Added

- Ticketed live window snapshots (`RasterSender::snapshot`, `SnapshotTicket`, `SnapshotAnswer`, `SnapshotRefusal`, `SnapshotPixels`) copying a slot's retained working image in a standalone GPU submission without drawing a frame, including hidden windows, via non-blocking doorbell-polled `map_async` with a 2 s timeout and a separate four-place snapshot answer record per slot (ADR-0472).
- `SceneSnapshot::keep_image` to force a full draw into the slot's retained image when retrying a `NoImage` snapshot refusal once.
- `window.screenshot` support in `UiRuntime` and `flui-app`'s raster host pending-ticket table, converting wide/float and BGRA working formats to 8-bit sRGB RGBA and answering with `CaptureSource::Presented` (while headless hosts keep answering `not_supported`).
