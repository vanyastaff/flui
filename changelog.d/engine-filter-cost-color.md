### Fixed
- `flui-engine`: recycle `DrawItem::Filter` input segments through `SegmentPool` on the single-segment path and keep `decal` empty when `support` is empty in `Projective` and `Resample` image-filter passes.
- `flui-engine`: skip redundant swapchain reconfiguration in `WindowSlot::set_display_color` for `SurfaceColor::Srgb8` windows whose format and output encoding do not depend on display colour updates.
