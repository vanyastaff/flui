### Changed

- `flui-engine`: classify each clip mask pixel against the 8x8 sample box before supersampling and read `ClipNode` by index, cutting nested `ClipRRect` + `ClipPath` frame time from 1190 ms to 2.77 ms on DX12 and 15.0 ms to 1.18 ms on Vulkan.
