### Added

- **`flui-painting`**: `PointLight3d` and `SpotLight3d`, added to a `Scene3d` with
  `Scene3d::punctual_light` (`PunctualLight3d`, at most `MAX_PUNCTUAL_LIGHTS` drawn), with the
  inverse-square falloff, range window and cone of glTF's `KHR_lights_punctual` (ADR-0435).
- **`flui-painting`**: `RadianceSh9`, an environment's radiance as nine spherical-harmonic
  coefficients, projected from an equirectangular image by `RadianceSh9::try_from_equirect`
  (`EnvironmentMapError`), and `EnvironmentLight3d::from_radiance`.
- **`flui-engine`**: a `Scene3d` shades point and spot lights in its PBR pass, and its environment
  as diffuse and rough specular image-based light through a precomputed split-sum DFG table.

### Changed

- **`flui-painting`**: `EnvironmentLight3d` holds `radiance: RadianceSh9` in place of
  `sky_color` and `ground_color`; `EnvironmentLight3d::new(sky, ground, intensity)` keeps its
  signature and projects the hemisphere. A scene's environment specular is the split-sum result
  instead of a tuned factor, so metals and glossy surfaces under the default environment shade
  differently.
