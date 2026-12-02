### Changed

- **`flui-cli`**: a `flui.toml` that holds the `[hot_reload]` section of a host/worker project is
  refused, naming what replaces it: delete the section, move the worker and types crates into the
  host crate, and put `#[flui::main]` on a `run` function in its `src/lib.rs`, which `flui run`
  reloads as images.
