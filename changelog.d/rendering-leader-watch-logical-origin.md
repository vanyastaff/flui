### Fixed

- `LeaderGeometry::origin` is now reported in logical pixels (matching `LeaderGeometry::size`), so `LeaderWatch` and `GeometryObserver` report logical moves even when a simultaneous scale-factor change leaves the device-pixel corner unchanged, and queue nothing for stationary children across scale-factor changes.

