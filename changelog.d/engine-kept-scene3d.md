### Added

- `Scene3d::content_hash` in `flui-painting`: a hash of everything the scene's `PartialEq` compares, computed once per value, equal for two scenes built apart with equal content.
- `MemoryHolderKind::SceneImages` in `flui-foundation`, reported in frame telemetry as `memory_scene_images_bytes`, and `RasterCounters::scene3d_viewports_clamped`, the 3D viewports, card surfaces and live material surfaces drawn smaller than asked at the 4096-texel size limit, in frame telemetry, `FrameReport` and the devtools timeline.

### Changed

- A still `Scene3d` in `flui-engine` keeps its resolved image in its window's cache from its second frame on, and later frames composite that image without running its shadow, PBR or WBOIT passes, whatever damage or sampled track forces the frame (ADR-0473). A scene whose camera, instances, lights, logical or pixel size or format changes renders again; a scene with a 2D display-list or layer surface renders every frame. The images are charged to the memory ledger's cache class and age and evict with its other entries; a `Critical` notice or an out-of-memory fault releases them, also between a faulted frame and the next.
- An axis-aligned 3D scene on the device grid, at rest or sliding by a pure translation, is drawn on whole device pixels at its fitted size and composited texel for texel; under a moving scale, rotation or shear it composites linearly.
- A 3D viewport, card surface or live material surface past the size limit is counted in each frame's report and warned of once per window, where before it was magnified in silence.
