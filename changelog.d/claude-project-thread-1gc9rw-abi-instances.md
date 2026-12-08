### Fixed

- **`flui-hot-reload`**: the ABI token folds in the `TypeId` of a `flui-layer`, `flui-rendering` and `flui-view` type, so a plugin image that links other instances of those crates (built by a separate Cargo invocation with differently unified features) is refused at load instead of failing on its first frame.
