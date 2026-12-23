### Added

- `WidgetsBinding::reclaim`, `BuildOwner::reclaim` and
  `BuildOwner::dirty_queue_room_bytes` in `flui-view`: the room the build
  owner's dirty queue and its rebuild reasons grew, given back under memory
  pressure.

### Changed

- A memory-pressure notice now frees each presentation's build-queue room as
  well: what the largest rebuild since the last notice grew it to. Builds
  between notices keep the room as before.
