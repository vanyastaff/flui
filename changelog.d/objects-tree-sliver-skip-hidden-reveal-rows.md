### Fixed

- `RenderTreeSliver` skips rows hidden whole by a reveal clip during band cutting and absent-row requests, so large revealing blocks (> 1,000 rows) do not build hidden rows or starve visible rows after them.
