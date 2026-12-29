### Added

- `PbrMaterial::emissive_map`, `occlusion_map` with `occlusion_strength`, and `normal_scale`: a 3D
  material gives off the light of a picture, darkens the light of its surroundings in its creases,
  and scales how far its normal map tilts. `Scene3d::from_glb_bytes` reads them, and
  `KHR_materials_emissive_strength` with them.

### Changed

- A `.glb` whose material states a factor past what a number can hold, or a glow below nothing, is refused.
