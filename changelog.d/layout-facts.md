### Added

- `RenderBox::inspect_layout` and `RenderSliver::inspect_layout`: a render object writes what
  its layout computed beyond its geometry there, and the render tree reports it as a fact of
  the node beside its constraints and size. `Inspect::inspect` holds the configuration alone.
- `flui_foundation::inspect::Shared::minted`: an object nodes share by an identity the process
  minted. `LayerLink` and `TextureId` describe themselves so (`TextureId::shared`).
- `flui_rendering::testing::RenderTester::run_mount`: the tree mounted and not laid out.

### Changed

- The layout outputs of `RenderSliverList`, `RenderSliverGrid`, `RenderSliverFixedExtentList`,
  `RenderSliverMainAxisGroup`, `RenderSliverCarousel`, `RenderShrinkWrappingViewport`,
  `RenderLayoutBuilder`, `RenderToolbarItems`, `RenderListener`, `RenderWrap`,
  `RenderAnimatedSize` and the floating persistent headers are facts of their node, read with
  `SnapshotNode::fact`, no longer fields.
- `RenderViewport` and `RenderShrinkWrappingViewport` no longer describe a `scroll_offset`:
  the position owns it, and each sliver's constraints carry the offset its layout used.
- A layer link (`link`, `start_handle`, `end_handle`) and a texture (`texture`) describe
  themselves as shared objects (`LayerLink#1`, `Texture#1`), not as the number the process
  minted.
