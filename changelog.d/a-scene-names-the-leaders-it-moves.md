### Added

- **`flui-layer`**: `WatchedLeaders` answers which of the leaders somebody watches a new
  `SceneVersion` may draw elsewhere than the one before it. It compares what the two versions do not
  share: the leaders under nothing that changed are not visited.
- **`flui-testing`**: `ProbeReport::leaders_read` is how many readings of a watched leader a frame made.

### Changed

- **`flui-rendering`**, **`flui-widgets`**: a frame reads the leaders under what it changed, and no
  longer the leader of every `LeaderWatch`, `GeometryObserver` and `VisibilityObserver`. One inside a
  follower, published more than once or outside the painted tree is still read in each. A spinner
  turning beside 300 observed rows costs a ninth of the instructions it did.
