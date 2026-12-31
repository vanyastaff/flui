### Changed

- `Image::alignment` and `Container::alignment` in `flui-widgets` take an `AlignmentDirectional` too, and place the image or the child by the `Directionality` around them. An `Alignment` is taken as before.
- `ImagePlacement` in `flui-painting` has the type of its alignment as a parameter, `Alignment` by default, and `map_alignment` gives it another; `Image::placement` takes a placement of either kind.
