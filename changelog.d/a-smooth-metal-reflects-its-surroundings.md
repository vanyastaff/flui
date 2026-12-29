### Added

- **`flui-painting`**, **`flui-engine`**: `EnvironmentMap`, the surroundings a `Scene3d` reflects, filtered from an equirectangular image by `EnvironmentMap::try_from_equirect` and given to a scene with `EnvironmentLight3d::from_map`: a smooth metal mirrors them, a rougher one blurs them (ADR-0569).
- **`flui-foundation`**: `MemoryHolderKind::SceneEnvironments`, the bytes of those maps on the GPU, in frame telemetry as `memory_scene_environments_bytes`; `EnvironmentMapError::IdExhausted` in **`flui-painting`**.

### Changed

- **`flui-painting`**: `EnvironmentLight3d` has a `reflection` and is `Clone`, no longer `Copy`.
