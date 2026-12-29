### Changed

- `WidgetStatesController` keeps its listeners in the allocation of its states: every interactive
  control makes one allocation less when it mounts.
