### Added

- **`flui-layer`**, **`flui-engine`**: `DxgiSharedHandle` and `SurfaceMemory::DxgiSharedHandle`
  on Windows, imported without copying on Direct3D 12 via `ID3D12Device::OpenSharedHandle` and
  `wgpu::hal::dx12::Device::texture_from_raw`, with multi-planar `NV12` plane views (`Plane0`
  luma and `Plane1` chroma) when the adapter exposes `TEXTURE_FORMAT_NV12`
  ([ADR-0444](/docs/adr/ADR-0444-an-external-surface-is-lent-for-one-access-that-ends-when-the-gpu-has-run-the-frames-that-sampled-it.md)).
