### Added

- **`flui-painting`**: `MAX_BLUR_RADIUS` and `MAX_MORPHOLOGY_RADIUS`, the limits a blur pass and a
  dilate or erode take, and `ImageFilter::blur_kernel_sigma`, `blur_kernel_radius`,
  `blur_downsample_levels`, `blur_reduced_sigma` and `kawase_tap_offset`, which the renderer and
  the damage closure share.

### Changed

- **`flui-engine`**: a Gaussian blur pass reads at most 36 texels on each side; a larger sigma in
  any tile mode or ratio of its axes halves its input along that axis before the pass, so a blur
  of sigma 100 no longer refuses the frame on the sampling budget. A blur draws the sigma it is
  given on every route, so an animated sigma crosses each change of route without a jump: 12,
  where the Dual Kawase pyramid takes over, each change of the pyramid's depth, and about 66.4,
  past which the halved Gaussian draws it.
- **`flui-painting`**: `ImageFilter::desired_kawase_levels` returns the shallowest pyramid depth
  from 3 to 5 whose tap offset draws both sigmas, and `None` past what depth 5 draws.

### Fixed

- **`flui-engine`**: a dilate or erode past radius 512 draws the radius its plan and its damage
  hold; a `Repeat` or `Mirror` blur over content wider than the viewport tiles the content's
  period at any pass of a filter chain, not the edge of the frame it was cut to, where holding
  the period keeps the frame within twice the extent the blur reads along that axis.
- **`flui-layer`**: a backdrop blur whose tile mode is not `Decal` closes damage over its read
  area instead of the whole surface, so damage outside its reach repaints a partial frame.
