### Added

- **`flui-layer`**: `YuvPrimaries` (`Bt601`, `Bt709`, `Bt2020`), `YuvTransfer` (`Sdr`, `Pq`, `Hlg`), and `YuvColor::{with_primaries, with_transfer, primaries_to_srgb_rows, to_working_srgb}` so `NV12` and 10-bit `P010` external surfaces carry wide-gamut primaries and SMPTE ST 2084 PQ or ARIB STD-B67 HLG transfer curves into the extended-range sRGB working space ([ADR-0444](/docs/adr/ADR-0444-an-external-surface-is-lent-for-one-access-that-ends-when-the-gpu-has-run-the-frames-that-sampled-it.md), [ADR-0477](/docs/adr/ADR-0477-an-hdr-image-is-scene-referred-in-the-working-target-and-a-gain-map-is-weighted-by-its-windows-headroom-where-the-image-is-sampled.md)).

### Fixed

- **`flui-engine`**: `Scene3d` PBR material `base_color_texture` images and `CardScene3d` projective image cards now weight ISO 21496-1 and Ultra HDR gain maps by the window's headroom and hue-scale `ImageRange::Hdr` images at `headroom = 1.0`, while keeping normal and metallic-roughness maps as linear data and dropping kept 3D scene images when a window's headroom changes ([ADR-0473](/docs/adr/ADR-0473-a-still-3d-scene-keeps-its-resolved-image-in-its-windows-cache-and-composites-pixel-exact-at-rest.md), [ADR-0477](/docs/adr/ADR-0477-an-hdr-image-is-scene-referred-in-the-working-target-and-a-gain-map-is-weighted-by-its-windows-headroom-where-the-image-is-sampled.md)).
