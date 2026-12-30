### Fixed

- **`flui-widgets`**: an unmounted `Router` lets go of its page function and its transitions, as it does of its
  guard. An application whose page function kept the Router's handle held the whole navigation in memory for as long as
  the process ran.
