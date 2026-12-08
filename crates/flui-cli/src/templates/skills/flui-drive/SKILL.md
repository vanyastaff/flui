---
name: flui-drive
description: Run a FLUI application and drive it from the agent through the flui MCP server, reading its accessibility tree, acting on elements, waiting for changes and reloading after an edit. Use when asked to try, click through, reproduce a bug in, or check a change in the running application.
---

# Driving the running application

`flui run --agent` starts the application with its development agent and writes the session
file `target/flui-agent.json`. `flui mcp`, which this project's `.mcp.json` registers as the
`flui` MCP server, connects to it on the first tool call, so the server may start before the
application does and survives the application restarting.

## Steps

1. Start the application in a terminal of its own: `flui run --agent`. It keeps running and
   rebuilds on each save.
2. `flui_windows` lists its windows. With one window, the other tools need no `window`.
3. `flui_locate` finds elements by what a user sees: a `role` (`button`, `check_box`,
   `text_input`), a `name`, a `value`, a `state`. `flui_read` returns the whole tree, bounded
   by `max_depth` and `max_nodes`.
4. `flui_act` performs an action an element lists in its `actions`: `invoke`, `toggle`,
   `set_value`, `focus`, `scroll_into_view` and others.
5. `flui_wait` holds until an element appears, goes, matches or the window settles. Use it
   after an action instead of reading in a loop.
6. After editing the sources, `flui_reload` rebuilds and applies the build, and says whether
   it failed and why.
7. `flui_motion` pauses or steps the animation clock so a read sees a settled frame.

## Rules

- An element handle (`e12`) is valid for the tree that reported it: locate again after the
  application changes.
- A failure carries a stable `code` and a `retry` hint. `busy` and `timeout` with retry `soon`
  are worth repeating; a `timeout` whose effect is `may_have_run` is read before repeating.
- An element that cannot be found has no semantics: give it a label or a role in the view
  rather than guessing at coordinates.
- What you checked by hand becomes a scenario (the `flui-tests` skill), so the next change
  is checked without you.
