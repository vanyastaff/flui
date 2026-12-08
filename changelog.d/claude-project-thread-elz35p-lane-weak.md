### Changed

- **`flui-interaction`**: `PressProbe` and the interaction dispatch handle are owner-thread
  values. They hold their lane weakly, so neither is `Send` or `Sync`, and `PressProbe` is no
  longer `Copy`.

### Removed

- **`flui-interaction`**: `InteractionDispatchError::WrongThread`, which nothing produced once
  the dispatch handle cannot leave its thread.
