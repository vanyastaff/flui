### Added

- `SliverClipRect` and `SliverClipRRect` in `flui-widgets` clip a sliver to a rectangle or a
  rounded rectangle over everything it can paint. Under a pinned header the clip's leading edge
  stays at the header's trailing edge (`ClipOverlapBehavior::FollowEdge`, the default), keeps
  the whole rectangle (`None`) or, for the rounded clip, keeps its corners and slides under the
  header (`PreserveShape`). A point outside the clip does not hit the sliver, and its semantics
  and input regions are cut to the clip's rectangle. The rectangle clips with `Clip::HardEdge`
  and the rounded one with `Clip::AntiAlias` by default.
- `RenderSliverClip<S>` in `flui-objects`, with the aliases `RenderSliverClipRect` and
  `RenderSliverClipRRect`, the `ClipOverlapBehavior` enum and the sealed `SliverClipGeometry`
  trait. `ClipOverlapBehavior` is in the `flui-widgets` prelude.
