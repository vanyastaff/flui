### Fixed

- **`flui-rendering`**: a frame over `GeometryObserver`s and `VisibilityObserver`s walks each
  observer's layers once instead of twice; a spinner turning over 100 observed rows costs 35% fewer
  instructions.
