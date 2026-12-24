### Removed

- `flui_rendering::protocol::{LayoutCapability, HitTestCapability}` and the marker types
  `BoxLayout`, `BoxHitTest`, `SliverLayout` and `SliverHitTest` (also gone from the crate root
  and from `flui::rendering`): a protocol's types are associated types of `Protocol` itself.
  Write `P::Constraints` for `<P::Layout as LayoutCapability>::Constraints`, and take the contexts by
  their own names, `LayoutContext<'ctx, P, A, PD>` and `HitTestContext<'ctx, P, A, PD>`.
- The aliases `ProtocolConstraints<P>`, `ProtocolGeometry<P>`, `ProtocolPosition<P>` and
  `ProtocolHitResult<P>`: write `P::Constraints`, `P::Geometry` and `P::Position`,
  or the concrete type (`BoxConstraints`, `Size`, `Offset`, `SliverGeometry`,
  `MainAxisPosition`, …) where the protocol is known.
- `flui_rendering::protocol::prelude`: import from `flui_rendering::protocol` by name.
- The public modules `flui_rendering::protocol::box_protocol` and
  `flui_rendering::protocol::sliver_protocol`: every public item they held is at
  `flui_rendering::protocol::…` (for example
  `protocol::ErasedBoxLayoutContext`).

### Changed

- `Protocol` carries `Constraints`, `Geometry` and `Position` as its own associated types.
- `Protocol` and its associated types no longer require `Send + Sync`: a protocol's values live
  on the thread of the pipeline owner that lays them out.
