### Added

- **`TextAnchor`** names a place in a text: `Text`, `EditableText`, `RawTextField` and Material's
  `TextField` take `.anchor(&anchor, AnchoredText::Range(6..10))`, or `AnchoredText::Caret` for a
  caret. `TextFollower` stands a widget by that place, or by its start or end (`LeaderPart`), in the
  frame that moves the text, with nothing built for it. `TextAnchorObserver` reports the place after
  each frame that changed it: its rectangle, its two ends, its box on each line, the map to the
  window and the clip (ADR-0553).
- `TextEditingController::caret_position` gives the caret with the side of a soft wrap it is on.
- **`LinkClaims`** and `RenderFollowerLayer::of_claims` (flui-objects) follow the newest of several
  leaders. `RenderFollowerLayer::with_leader_part` stands by one end of its leader.
- `LeaderWatch::parts` and `SceneVersion::leader` read the ends and boxes of a leader in a text.
- A test whose application never settles names the line of the `TextAnchor` whose observer asks for
  each frame, in a debug build (`PostFrameHandle::asking_for`).

### Removed

- `SceneVersion::leader_size`: `SceneVersion::leader` gives the whole layer.
