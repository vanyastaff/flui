### Added

- **`flui-painting`**: a `.glb` packed by meshopt reads: `KHR_meshopt_compression`, and the
  `EXT_meshopt_compression` that `gltfpack -c` and `-cc` write. The `COLOR` filter is not read, as no vertex colour is.

### Changed

- **`flui-painting`**: a `.glb` whose accessor names a view of a buffer other than the one in the file is refused
  (it was read from that one), as is one whose primitives name more than 6 291 456 indices together.

### Fixed

- **`flui-painting`**: a mesh that stands on less than about 1e-19 of a texture's width gets the tangents and the side
  its coordinates say. They were of no length.
