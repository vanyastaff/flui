### Changed

- **`flui-painting`**, **`flui-engine`**: a release binary built with whole-program optimisation, as `flui create` sets it up, holds the drawing of 3D scenes, mesh gradients, vertex meshes and sprite atlases only where the application draws one ([ADR-0594](/docs/adr/ADR-0594-a-binary-holds-the-drawing-of-a-payload-only-where-the-program-records-one.md)). There is nothing to turn on.

### Added

- **`flui-painting`**: `DisplayList::accept_from_other_images`, for a host that draws lists recorded by a library it loaded with a copy of the framework of its own. Such a host has to call it before the first of them, or drawing panics; `AppConfig::dev_scene` and `flui-hot-reload`'s scene plugins do.
