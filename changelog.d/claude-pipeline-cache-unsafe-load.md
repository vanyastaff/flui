### Changed

- `GpuContext::load_pipeline_cache` is an `unsafe fn`. The driver trusts the cache data it is handed, and the stored envelope's digest catches accidents, not forgeries, so its caller promises that nothing but the engine writes `flui_engine::PIPELINE_CACHE` in the storage it passes.

### Security

- A widget's storage refuses `flui_engine::PIPELINE_CACHE`: before, widget code could write a forged pipeline cache that the next launch handed to the GPU driver.
