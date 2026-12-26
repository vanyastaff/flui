### Fixed

- **`flui-interaction`**: closing a `FocusManager` from a focus listener keeps the panic of another
  node's listener that ran before it in the same change, as a close from the manager's own listeners
  does, and tells nobody of the close.
