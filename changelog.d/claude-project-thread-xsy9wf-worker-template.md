### Removed

- **`flui-cli`**: `flui create --hot-reload` and its host, worker and types workspace. A project
  `flui create` writes reloads under `flui run` as images, with nothing in it for reload
  (ADR-0394 §7). A project the removed template wrote moves to one crate whose library holds
  `#[flui::main]`, since `flui run` no longer runs a host/worker workspace.
- **examples**: `hot_reload_counter`, the hand-written host, worker and types workspace.
