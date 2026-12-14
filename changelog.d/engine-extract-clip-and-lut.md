### Changed

- `flui-engine`: extracted `ClipReplayState` (backed by an 8-slot `SmallLru` for unclipped target bindings and resetting `ClipTape` buffers on critical reclaim) into `replay::clip` and `LutCache` into `filters::lut`, trimming `GpuReplay` and `GpuResources` to focused domain owners.

