### Fixed

- A `Row`, `Column` or `Flex` in `flui-widgets` given a NaN or infinite
  `spacing` now lays out as if the spacing were zero. Before, a release build
  placed every child after the first at a NaN offset, so those children
  vanished and a flexible child got no room. A debug build panicked on the
  first build but let the value through on a rebuild. Negative spacing,
  which overlaps the children, is unchanged.
