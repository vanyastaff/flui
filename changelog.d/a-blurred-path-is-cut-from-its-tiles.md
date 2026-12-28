### Fixed

- **`flui-engine`**: the shadow of a path and a path with a `MaskFilter` no longer show the pixel grid at their edge under a blur narrower than a pixel, and `BlurStyle::Solid`, `Outer` and `Inner` follow a smooth contour: the mask that is blurred is cut from the path's tiles.
