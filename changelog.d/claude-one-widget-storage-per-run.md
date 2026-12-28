### Fixed

- Every widget of a run is now handed one storage in `flui-app`, not a new
  one per acquisition. A `Persisted` document reopened under the same name is
  the same value to the flush registry again: its earlier committed write is
  seen, two documents of one name no longer write at once, and the registry no
  longer keeps a committed record for every open.
