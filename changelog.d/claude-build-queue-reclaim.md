### Added

- `WidgetsBinding::reclaim`, `BuildOwner::reclaim` and
  `BuildOwner::dirty_queue_room_bytes` in `flui-view`: the room the build
  owner's dirty queue and its rebuild reasons grew, given back under memory
  pressure.

### Changed

- A memory-pressure notice now frees each presentation's build-queue room as
  well: about 450 bytes per dashboard row, 1.4 MB at 3 000 rows. Builds between
  notices keep the room as before.
