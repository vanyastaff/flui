### Changed

- A Material button (`TextButton`, `ElevatedButton`, `FilledButton`,
  `OutlinedButton`, `IconButton`) computes its default style once per theme
  and keeps it across rebuilds, instead of allocating it on every build.
