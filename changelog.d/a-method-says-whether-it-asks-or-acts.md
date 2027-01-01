### Changed

- **`flui-platform`**: `NativeViewEvents::leaves` is `left`, beside `focused` and `unfocused`.
- **`flui-testing`**: `NativeViewHost::leaves` is `leave`.
- **`flui-driver`**: `is_foreign` of a page's origin is `foreign_origin_script`: it returns the
  JavaScript expression that answers, not the answer.
