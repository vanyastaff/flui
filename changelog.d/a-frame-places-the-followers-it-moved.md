### Added

- **`flui-layer`**: `SceneOwner::moved_followers` names the followers the last applied patch moved, as `MovedFollowers`, for a reader that keeps where each stands.
- **`flui-testing`**: `ProbeReport::followers_read` counts the followers whose place a frame read for hit tests.

### Changed

- **`flui-rendering`**: `PipelineOwner::scene_applied` and `PipelineCell::scene_applied` take the `SceneOwner` the patch was applied to in place of the version, and read the place of the followers the patch moved or whose boundary was painted, not of every follower of the scene.

### Fixed

- **`flui-layer`**: an animated effect no longer repaints every tooltip, handle or marker (a follower that hides with its leader's clips) of its repaint boundary: only a change that moves, shows or hides one does.
- **`flui-layer`**: a follower inside a menu, or by anything that is a follower itself, is repainted where that one starts or stops hiding with its leader's clips; its old pixels could stay.
- **`flui-layer`**: an effect with more than sixteen children, one of which lands nowhere finite, reads the follower among them.
