### Fixed

- **`flui-interaction`**: closing a `FocusManager` from a focus listener keeps the panic of a
  listener that ran before it in the same change, on the same node or on another one, as well as in a
  change of whether a node can take focus, and tells nobody of the close.
- **`flui-interaction`**: a `FocusManager::close` in which a node's listener panicked no longer
  tells the manager's listeners after it.
