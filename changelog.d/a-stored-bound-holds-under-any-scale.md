### Fixed

- **`flui-layer`**: a scene node under an ancestor that scales it below 1 (a thumbnail, a canvas zoomed out, a
  browser window zoomed out) keeps the pixel the anti-aliased edge of a clip in its content shares with what the clip
  cut away. The cull dropped the node, and moving it left that pixel stale.
- **`flui-layer`**: a shadow or a mask blur under a transform that scales the axes apart is redrawn as far along the
  axis scaled less as along the other, as the renderer blurs it. A partial frame left a strip at its edge stale.
- **`flui-foundation`**: `RRect::normalized` and `RSuperellipse::normalized` square a corner without a positive radius
  on both axes before they fit the others, so it takes no room from them: `contains`, a rounded clip and
  `Canvas::draw_rrect` have the corners `Path::from_rrect` draws. A corner of `(200, 0)` on a box 100 wide halved the
  radii of the other three.
- **`flui-objects`**: a sliver clip that keeps its corners as they are (`PreserveShape`) counts a corner without a
  positive radius on both axes as the square one it draws, so its edge moves with the visible part as a rectangle's does.

### Added

- **`flui-foundation`**: `Rect::shown_through`, the part of a clip box a pixel can show some ink through: what the two
  share, or the strip of the clip nearest to the ink.
