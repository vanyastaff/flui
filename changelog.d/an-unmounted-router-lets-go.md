### Fixed

- **`flui-widgets`**: an unmounted `Router` lets go of its page function and its transitions, as it does of its
  guard. Where the page function kept the Router's handle, as an application's shared state does, neither was ever
  freed.
