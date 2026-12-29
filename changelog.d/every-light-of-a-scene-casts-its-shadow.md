### Added

- **`flui-painting`**, **`flui-engine`**: a point or spot light of a `Scene3d` casts shadows with `PointLight3d::shadows` and `SpotLight3d::shadows`, up to the eight a scene shades with at once (ADR-0572).

### Fixed

- **`flui-engine`**: each of the four directional lights a scene shades with casts a shadow where it asks for one, not only the first. A double-sided mesh casts one from both its faces.
