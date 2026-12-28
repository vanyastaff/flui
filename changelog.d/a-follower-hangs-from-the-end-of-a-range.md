### Added

- **`flui-layer`**: a `LeaderLayer` over a place in a text carries its two ends and its boxes
  (`LeaderParts`), and `FollowerLayer::with_leader_part` aligns a follower within an end, on the side
  that is free of the text in either script; `FollowerLayer::anchor_point` is the point it hangs from
  ([ADR-0553](/docs/adr/ADR-0553-a-place-in-a-text-is-a-leader-in-the-scene.md)).
- **`flui-painting`**: `TextBox` is `Copy` and `PartialEq`.

### Changed

- **`flui-layer`**: `LeaderLayer` is no longer `Copy`.
