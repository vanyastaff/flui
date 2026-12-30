### Added

- **`flui-painting`**: a 3D mesh takes a second set of texture coordinates (`Mesh3d::with_second_uvs`), and a material
  names the maps it reads there (`PbrMaterial::at_second_uvs`): shade baked once over a wall whose bricks repeat. A
  vertex takes no more memory for it
  ([ADR-0611](/docs/adr/ADR-0611-a-mesh-has-two-sets-of-texture-coordinates-in-the-bytes-of-one.md)).

### Fixed

- **`flui-painting`**: a `.glb` whose maps lie at two sets of coordinates, or at one moved in two ways, is shown with all
  of them. The maps that did not lie with the first were left out. The sampler of the first holds for all.
