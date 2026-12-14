### Fixed

- Skipped unattached dirty nodes in `SemanticsOwner::publish_incremental`, synchronized `revision`, `full_publish_pending`, dirty bits, and diagnostics in `SemanticsOwner::set_callback`, and maintained child `parent` links in `SemanticsTree::replace_node` (`flui-semantics`).
- Sanitized non-finite bounds and scroll metrics in AccessKit translation and rejected subnormal `device_pixel_ratio` values in `SemanticsOwner::set_device_pixel_ratio` and `logical_bounds` (`flui-semantics`).
- Rejected overflowing `(to - from)` spans in `CubicBezierTrack::try_new` and non-finite carried velocity in `CubicBezierTrack::try_continuing_from` (`flui-layer`).
- Rejected non-finite coordinates in `Layer::clip_admits`, `LayerTree::find_annotations`, and `SceneVersion::find_annotation`, and ensured `NaN` `full_above` triggers `FullReason::AboveThreshold` (`flui-layer`).

### Changed

- Replaced the linear tree scan in `hit_rects_of` with `O(1)` `find_by_accessibility_id` (`flui-semantics`) and avoided `O(F^2)` scans in `TextureUpdates::merge` and `TextureRegistry::take_updates_into` (`flui-layer`).
