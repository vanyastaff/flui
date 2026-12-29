### Changed

- **`flui-foundation`**: a `RenderId` is a sealed key, the seal its owner leased, a 25-bit
  `Count` and a 26-bit slot, and resolves in no other owner of the process
  ([ADR-0565](/docs/adr/ADR-0565-a-render-id-carries-its-owners-seal-above-its-count-and-resolves-in-no-other-owner.md)).
  It has no `as_u64`, `from_u64`, `generation` or `new_gen`: outside its owner it is named by
  `name()`, a `SlotName`, and a test builds `RenderId::fixture(slot, count)`. A generational
  marker names its key form through `GenDomain`. An inspector's `Link::Render` holds a
  `SlotName`, and a link whose slot or suffix has a leading zero is refused, so a node has one
  text.
- **`flui-rendering`**: `PipelineOwner::try_new`, `try_new_with_capacity` and `RenderTree::try_new`
  answer `SealRefused` when no seal is free; `new` and
  `new_with_capacity` exist with the `testing` feature, and `RenderTree` has no `Default`.
  `set_root_id` answers whether the root slot holds the id, and refuses one the tree does not
  hold. `render_id_named` resolves a name back to the owner's id.
- **`flui-runtime`**: `PresentationFactory::assemble` and `UiRuntime::assemble_presentation`
  answer `RefusedAssembly` with the window and its reason; `UiRuntimeError` and
  `PublicationError` gain `RenderOwners`, and `RenderingBinding::new` returns a `Result`.
- **`flui-sdk`**: `PluginPipeline::mount` returns a `Result`, and a plugin whose owner gets no
  seal skips the frame and mounts again at the next build.

### Fixed

- **`flui-rendering`**: an id minted by one `PipelineOwner` no longer names a node, mints a
  capability or enters the root slot, a removal batch or a teardown of another owner whose slot
  holds the same generation.
