### Added

- A window's log reaches its development agent: every panic the runtime contains in a view, in
  a callback its owner turn runs or in a sampling step, and every frame dropped by a panic, a
  layout or paint error or a lost device, is an entry of a bounded journal that `window.log`
  reads after a sequence number and that subscribers receive as `window.log_entry_added` events
  (protocol 0.41). `flui mcp` serves it as the `window_log` tool, with the panic's text in a
  debug build, the lifecycle hook, frame step or sampling stage, and a view's element path.
