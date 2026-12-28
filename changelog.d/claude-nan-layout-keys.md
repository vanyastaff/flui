### Fixed

- `BoxConstraints`, `SliverConstraints`, `SliverGeometry`, `BoxParentData`, `FlexParentData`,
  `StackParentData`, `SliverParentData` and `SliverPhysicalParentData` in `flui-rendering`
  compare a NaN field as equal to itself, as their `Hash` already did, so a value holding NaN
  keeps `Eq`'s promise and is found again as a map key. Every other comparison is unchanged.
