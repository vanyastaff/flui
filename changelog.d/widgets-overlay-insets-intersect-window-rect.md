### Fixed

- `PlacementArea::of` intersects window safe-area and keyboard insets with the enclosing `Overlay`'s rectangle in window coordinates, so an inset navigator only avoids the portion of window insets that actually overlaps its overlay.
