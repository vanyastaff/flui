### Changed

- **`flui-macros`**, **`flui-foundation`**: `#[derive(Inspect)]` on fieldless enums now delegates `Inspect::inspect` to `ToValue::to_value` and indexes one static space-delimited variant table instead of emitting two per-variant match tables.

### Fixed

- **`flui-rendering`**, **`flui-objects`**: parents whose layout pass left `NEEDS_LAYOUT` set for an unpoisoned retriable direct-child failure are now marked `RenderFlags::LAYOUT_UNSETTLED` (including on constraint-change relayouts and when a sibling poisons in the same pass), so `PipelineOwner::shows`, hit testing and semantics skip them alongside paint until the child settles or poisons.
- **`flui-app`**: loop-level frame wakes (`frame_wake_callback`, `wake_frame`) now retain every open window's redraw requester instead of overwriting earlier windows when a secondary window opens or stranding surviving windows when a sibling closes.
