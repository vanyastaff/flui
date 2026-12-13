### Fixed

- `LeaderWatch::absence_epoch` now tracks each departure from the painted scene, and `GeometryObserver` compares `(ObservedGeometry, absence_epoch)` so an offstage round trip spanned by a deferred post-frame delivery still reports the child's return.
