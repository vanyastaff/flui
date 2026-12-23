### Added

- `PipelineOwner::reclaim` and `PipelineCell::reclaim` give back the room a
  pipeline's dirty queues grew; `PipelineOwner::dirty_queue_room_bytes` reads it.
  `SlotIndex::shrink` and `SlotIndex::capacity` in `flui-foundation`.

### Changed

- A memory-pressure notice now frees each presentation's dirty-queue room as
  well: what a frame that marked many nodes at once left in the queues. Frames
  between notices keep the room as before.
