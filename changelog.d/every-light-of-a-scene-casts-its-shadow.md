### Added

- **`flui-painting`**, **`flui-engine`**: a point or spot light of a `Scene3d` casts shadows with `PointLight3d::shadows` and `SpotLight3d::shadows`, up to the eight a scene shades with at once (ADR-0571).

### Fixed

- **`flui-engine`**: every directional light with `casts_shadows` casts one, not only the first.
