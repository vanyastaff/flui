### Changed

- Decomposed `gpu_context.rs` (`2,295 -> 1,000` lines) into focused `gpu_context::rebuild`, `gpu_context::warmup`, `gpu_context::textures`, and `#[cfg(test)] gpu_context::faults` submodules, consolidating 12 scattered test-only fields on `GpuContext` into `ContextFaults` (`flui-engine`).
