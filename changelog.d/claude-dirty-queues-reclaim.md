### Added

- `PipelineOwner::reclaim` and `PipelineCell::reclaim` give back the room a
  pipeline's dirty queues grew; `PipelineOwner::dirty_queue_room_bytes` reads it.
  `SlotIndex::shrink` and `SlotIndex::capacity` in `flui-foundation`.

### Changed

- A memory-pressure notice now frees each presentation's dirty-queue room as
  well: about 2.3 kB per dashboard row, 7.9 MB at 3 000 rows where the notice
  freed 1.0 MB. Frames between notices keep the room as before.
