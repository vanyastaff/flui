### Changed

- `flui-engine`: top-level modules now follow a 16-row downward import order enforced with zero exceptions by `top_level_modules_import_downward` (ADR-0458), moving `FrameGraph`, `LutCache`, `Scene3dResources` and `SceneImageHolder` out of `GpuResources` into `replay::ReplayResources` on `FramePainter`, folding 3D scene replay under `replay::scene3d`, and moving shared device, record and surface types to their owning layers.
