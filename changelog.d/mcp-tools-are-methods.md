### Added

- **`flui-cli`**: `flui mcp` lists every method of the agent protocol that a model can use as a tool
  named for it. With no flag it lists the core ones, now with gestures (`element_tap`,
  `element_type_text`, `element_press_keys`), `window_screenshot` as an image and `window_log`;
  `--caps control,input,inspect,…` adds groups, `--tools` and `--exclude-tools` choose by name,
  `--read-only` leaves the driver's seat to a person, and `--idle-timeout` gives it back when the
  model went silent. It serves MCP 2026-07-28 beside the revisions before it, and an act answers
  with what it changed in the tree (ADR-0421).
- **`flui-driver`**: `mcp::serve` (feature `mcp`) is that server over any input and output, `rows`
  is the method table for a front end that takes a method by name, and `rows::Row::text` writes an
  answer that holds elements as lines, within a number of bytes. `Driver::is_connected` says
  whether the conversation still stands.
- **`flui-protocol`**: `tree::outline_within` is the outline of a tree in at most so many bytes: it cuts
  the longest texts first, then the deepest elements, and says what it left out. `tree::element_line`
  is the line of one element, `tree::TextLimit` how much of a text a line holds and
  `tree::handle_of_line` the handle a line names.

### Changed

- **`flui-cli`**: the tools of `flui mcp` are named for their methods: `window_list`,
  `window_snapshot`, `element_locate`, `element_perform_action`, `wait_until`, and with
  `--caps control` `clock_set`, `app_reload` and `app_process`. Their parameters are the methods'
  own (`element_perform_action` takes `target`, `window_snapshot` takes `query`). A project made
  by `flui create` registers the server with `--caps control`; an older `.mcp.json` needs
  `"args": ["mcp", "--caps", "control"]` to keep the reload.
- **`flui-cli`**: a tool of `flui mcp` that answers with elements writes each as a line
  (`- button "Save" [ref=e12] [actions=invoke]`) in place of JSON: a window of 88 elements takes
  6.9 KB where its JSON takes 15.3 (ADR-0486). `max_tokens` bounds the answer. `flui drive` prints
  the same lines for `element locate`, an act and a wait; `--json` keeps the JSON.
- **`flui-cli`**: a pixel of the image `window_screenshot` answers with is a point of the window at
  any display scale, and the image is one a model reads whole. `flui drive window screenshot -o`
  writes the surface's own pixels.
- **`flui-protocol`**, **`flui-desktop-mcp`**: an outline quotes the role a toolkit gave an element it
  has no name for: `[native="Custom"]`. The elements a refusal names (`candidates`, `covered_by`) have
  their long texts cut, where the whole document of a field stood in the error.
- **`flui-protocol`**: version 0.54. `app.launch` moves to the `control` tier and `window.log` to
  the core one, so a tool list with no flag starts no process.

### Fixed

- **`flui-driver`**: an act whose conversation broke after it was sent fails with the effect
  `may_have_run`, where it read as never sent. **`flui-cli`**: so do `app_reload` and
  `flui drive app reload`.
- **`flui-runtime`**: an app under development serves 16 clients at once, where it served four:
  `flui run` with its reloads and `flui mcp` took all four, and `flui drive` beside them was turned
  away with "the token is wrong".
