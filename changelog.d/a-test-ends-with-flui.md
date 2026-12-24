### Fixed

- **`flui test`** on Linux, macOS and the BSDs: a test, and every other command `flui` runs outside the
  terminal's foreground group, ends with what it started when `flui` is killed or its terminal closes. It
  ran on, without its time limit. `flui_driver::process_tree` is public: it starts a command that ends
  with the process that started it.
