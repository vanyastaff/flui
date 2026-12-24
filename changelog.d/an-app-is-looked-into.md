### Added

- **`flui-cli`**: `flui inspect` opens a window beside an app started with `flui run --agent`: its
  widget, render, layer and semantics trees, its picture, and the properties of the node you select,
  the line of code that made its widget among them. A click on the picture selects what is in front
  there, a second one what is behind it, and a selected node is shown in each of the trees. It follows
  the app as it runs and as it is started again
  ([how](/crates/flui-cli/README.md#looking-into-a-running-app)).
- **`flui-driver`**: `session::Credentials` finds the app a `flui run --agent` started, for a tool of
  your own: `Credentials::find(None)` reads the nearest `target/flui-agent.json`, and `connect` gives a
  `Driver` over it.
- **`flui-protocol`**: `Preorder::into_nodes_at_depths` reads a tree of an answer without building it.
  `InspectReading::frame` is the last frame of the window that is in the reading, by its number in
  `window.frame`, so a client that follows the frames knows when to read again (protocol 0.69).

- **`flui-testing`**: `HeadlessWindow::with_snapshot` takes a refusal too, for a window that has no
  picture to give, and `HeadlessAgentService::with_screenshots` serves `window.screenshot` to a client.

### Fixed

- **`flui-runtime`**: `window.frame` is told as a frame is shown or skipped. On Wayland and Windows,
  where a frame is drawn on a thread of its own, the last one before an app went idle was told only
  with the next, and a wait for it ran to its timeout.

### Changed

- **`flui-runtime`**: a `window.screenshot` refused for want of a picture says why there is none: the
  window is covered or hidden, or a plugin draws it.
