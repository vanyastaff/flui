### Fixed

- `flui-rendering`: serving a poisoned sliver's last committed geometry clears `scroll_offset_correction`, preventing wrapper slivers (`RenderSliverPadding`, `RenderSliverMainAxisGroup`, `RenderSliverCrossAxisGroup`, `RenderSliverConstrainedCrossAxis`, `RenderSliverOffstage`) from replaying a failed child's prior correction on subsequent frames.
- `flui-objects`: removed the viewport-local `without_replayed_correction` workaround now that the layout walk clears `scroll_offset_correction` on served stand-ins directly.
