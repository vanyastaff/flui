### Changed

- The view and the render object of a removed element are destroyed after the frame that removed it, once its scene is handed to the renderer, and no longer in the build (ADR-0541). `dispose`, unmount hooks and the drop of a state keep their time. Release what has to be released on time in the state, in `RenderObject::detach` or in `did_unmount_render_object`.
- A destructor of a removed view or render object that panics fails no frame. The first of a window's turn is reported as `FrameFailureKind::DestructorPanic` with the type it came from, and the others are logged. The development agent's log lists it as `callback_panic` with that type as its `site`.
- `ElementTree::remove` and `remove_finalized` answer whether the element left. Its node waits in the `BuildOwner`, which hands it out with `take_retired`.
- `Observable` need not be `Clone`, so a provider that holds its data in an `Rc` can derive it.

### Added

- `Tester::take_destructor_panics` and `HeadlessHost::take_destructor_panics`: a late destructor that panicked fails a test at the next pump of its host, and at the next verb or the end of a `Tester`, unless the test takes the report.
- `PluginPipeline::take_destructor_panic`, the same report for a scene plugin, whose frame destroys what it removed before it returns.
- `flui_foundation::RetiredStack`, a queue of values that wait to be destroyed, with `WidgetsBinding::free_retired` and `PipelineCell::free_retired`, which destroy what left each tree.
