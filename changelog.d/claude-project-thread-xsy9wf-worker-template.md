### Removed

- **`flui-cli`**: `flui create --hot-reload` and its host, worker and types workspace. A project
  `flui create` writes reloads under `flui run` as images, with nothing in it for reload
  (ADR-0394 §7); a project the removed template wrote still runs, and moves to one crate whose
  library holds `#[flui::main]`.
- **examples**: `hot_reload_counter`, the hand-written host, worker and types workspace.
