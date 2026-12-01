### Fixed

- A `ScrollPosition` seeded past the end of content that fits its viewport (`ScrollPosition::fixed`, `ScrollPosition::with_writer`) is clamped by its first layout; before, it kept the seeded offset while the extents its first layout reported equalled the initial zero extents.
