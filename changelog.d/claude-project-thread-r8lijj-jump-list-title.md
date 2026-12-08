### Fixed

- **`flui-system`**: on Windows, setting a jump list no longer frees each task's title twice. The
  title's property value now owns a string of the COM allocator, where it pointed into a Rust
  buffer that the value's destructor freed before the buffer freed itself.
