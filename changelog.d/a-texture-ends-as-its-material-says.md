### Added

- **`flui-painting`**: `PbrMaterial::wrap` says what the maps of a 3D surface show past their sides: the texture again,
  turned round (`TextureWrap::Mirror`), or its last texels (`TextureWrap::Clamp`). `PbrMaterial::pixelated` keeps the
  texels of a small picture hard squares from near. A `.glb` brings both with its samplers.

### Changed

- **`flui-painting`**: a `.glb` whose sampler names a mode glTF does not have is refused (`GlbError::MalformedChunk`).

### Fixed

- **`flui-engine`**: a live interface on a 3D surface has clean sides. The pixels at one of them were mixed with the
  opposite one, and coordinates past them showed the interface again, where no tap reached it.
- **`flui-engine`**: a `.glb` whose texture ends at its sides or turns round is shown so. Every texture repeated.
