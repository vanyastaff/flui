### Added

- **`flui-painting`**: `MAX_MORPHOLOGY_RADIUS`, the limit a dilate or erode takes, which the
  renderer and the damage closure share.

### Fixed

- **`flui-engine`**: a dilate or erode past radius 512 draws the radius its plan and its damage
  hold; a `Repeat` or `Mirror` blur over content wider than the viewport tiles the content's
  period at any pass of a filter chain, not the edge of the frame it was cut to, where holding
  the period keeps the frame within twice the extent the blur reads along that axis.
- **`flui-layer`**: a backdrop blur whose tile mode is not `Decal` closes damage over its read
  area instead of the whole surface, so damage outside its reach repaints a partial frame.
