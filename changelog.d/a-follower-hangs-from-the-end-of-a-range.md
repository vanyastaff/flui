### Added

- **`flui-layer`**: a `LeaderLayer` over a range of text carries its two ends and its boxes
  (`LeaderParts`), and `FollowerLayer::with_leader_part` aligns a follower within an end, on the side
  that is free of the text in either script
  ([ADR-0553](/docs/adr/ADR-0553-a-place-in-a-text-is-a-leader-in-the-scene.md)).

### Changed

- **`flui-layer`**: `LeaderLayer` is no longer `Copy`, and `FollowerLayer::linked_offset` takes the
  leader and not its size.
