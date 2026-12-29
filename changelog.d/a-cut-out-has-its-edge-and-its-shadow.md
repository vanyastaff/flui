### Added

- `AlphaMode` says what the alpha of a 3D material means. `AlphaMode::Cutout` draws leaves and grilles by a cutoff, with smooth edges at four samples, a shadow of their shape and no order between them; `AlphaMode::Opaque` ignores alpha.
- A `.glb` with `alphaMode: MASK` is drawn by its `alphaCutoff`, and `Scene3d::encode_single_mesh_glb` writes the mode of a material.

### Changed

- `PbrMaterial::alpha_mode` replaces `PbrMaterial::alpha_blend`, field and method: write `alpha_mode(AlphaMode::Blend)` for `alpha_blend(true)`.

### Fixed

- A `.glb` material that is `OPAQUE`, or states no mode, ignores its alpha as glTF says. Its texture cut holes and its base colour could make it translucent.
