### Added

- `Scene3d::from_glb_bytes` places the lights a file states in `KHR_lights_punctual`: its suns,
  point lights and spot lights, where the file's nodes put them.

### Changed

- A `.glb` that places lights is lit by them and no longer by the light `Scene3d::new` starts with.
  Its `intensity` values are taken as they are, and none of the lights casts a shadow.
