### Changed

- `LeaderWatches::check` reuses an internal scratch buffer across applied scenes instead of allocating a fresh `Vec` of upgraded watch entries on every scene application.
