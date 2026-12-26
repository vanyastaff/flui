### Changed

- The view and the render object of a removed element are destroyed after the frame that removed it, once its scene is handed to the renderer, and no longer in the build (ADR-0541). `dispose`, unmount hooks and the drop of a state keep their time. Release what has to be released on time in the state, in `RenderObject::detach` or in `did_unmount_render_object`.
- A destructor of a removed view or render object that panics is reported as a contained callback panic that names it, and fails no frame.
- `ElementTree::remove` and `remove_finalized` answer whether the element left. Its node waits in the `BuildOwner`, which hands it out with `take_retired`.
- `InheritedData` need not be `Clone`, so a provider that holds its data in an `Rc` can derive it.

### Added

- `flui_foundation::Retired`, a queue of values that wait to be destroyed, with `WidgetsBinding::free_retired` and `PipelineCell::free_retired`, which destroy what left each tree.
