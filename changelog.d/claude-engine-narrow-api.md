### Removed

- **`flui-engine`**: `flui_engine::prelude` is gone. It gave 38 names a third path and no crate
  imported it; an entry point is named at the crate root (`flui_engine::RasterExecutor`) and a
  protocol type in its module (`flui_engine::executor::SlotConfig`).
