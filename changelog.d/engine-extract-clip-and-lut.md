### Changed

- `flui-engine`: extracted `ClipReplayState` (backed by an 8-slot `SmallLru` for unclipped target bindings) into `replay::clip` and `LutCache` into `filters::lut`, trimming `GpuReplay` and `GpuResources` to focused domain owners.

