### Added

- **`flui-widgets`**: `Video` is a video the application holds, played by the system, and `VideoView` shows it, in as many places as there are: one that goes
  from a line of a list to a page of its own plays on without a stop. `VideoProgress` is its bar. A video that plays builds nothing and asks for no
  frame: `Video::position` is a place, a moment and a speed. What it was asked for and what it does are two facts, and `Playing::Held` says why they
  differ: nobody sees it, the browser waits for a press, the film loads. One that nobody sees stands still, and gives its decoder back after others
  ([ADR-0604](/docs/adr/ADR-0604-a-video-is-an-object-the-application-holds-the-system-plays-it-and-its-position-is-an-anchor.md)).
- **`flui-platform`**: `video` holds the rules and the life of such a video, the same on every system, and what a player of the system implements
  (`VideoEngine`); `testing::ScriptedPlayer` plays one in a test.
- **`flui-video`**: the capability crate of the system's players, behind the feature `video` of `flui` (`flui add video`). On the Web it is a
  `<video>` element. A system that has none yet refuses a video, and `VideoView` shows its placeholder there.
- **`flui-view`**: two `WindowHandle`s are equal where they are of the same window.
- **`flui-layer`**: `FollowerLayer::with_origin`, the place of a follower in its page.

### Changed

- **Breaking:** **`flui-rendering`**: `PaintContext::with_leader` is `PaintContext::publish_leader`, which takes a `LeaderLayer`, whose offset is from the painting node, in place of a link and a size, and no closure: a leader is a place and holds nothing of what its node paints.

### Fixed

- **`flui-widgets`**: what stands in a `VisibilityObserver` or a `GeometryObserver` is painted in its place. It was painted as far again from the corner of its page.
- **`flui-objects`**: a `RenderFollowerLayer` whose leader is there puts its child on the leader wherever the follower itself is laid out. Its own offset in its page was added to the place.
