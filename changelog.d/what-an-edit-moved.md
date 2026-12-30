### Added

- **`flui-cli`**: the tool `window_layout_shifts` of `flui mcp` (`--caps control,layout`) tells a model what its edit moved, in
  a few lines: the server keeps the screen from before each `app_reload` by itself (ADR-0589 §5).
- **`flui-protocol`**: protocol 0.94, with `window.layout_shifts`, which the driver serves.
