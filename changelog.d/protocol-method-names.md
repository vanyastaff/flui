### Changed

- **`flui-protocol`**: protocol 0.42 names every method `group.member` in a closed table of
  groups (`GROUPS`, each a `GroupKind`) and every event as a method is named
  ([ADR-0403](/docs/adr/ADR-0403-a-protocol-method-is-named-for-its-subject-or-its-instrument.md)).
  An app that speaks 0.42 refuses older clients and every old name, with no alias.
  - Methods: `audit.a11y` is `audit.accessibility`, `build.report` is
    `overlay.show_build_status`, `capture.presented` and `capture.rendered` are
    `window.screenshot` and `window.rendered_screenshot`, `element.scroll_until` is
    `element.scroll_until_visible`, `input.perform` and `input.release` are
    `input.perform_actions` and `input.release_actions`, `inspect.widgets`, `inspect.render` and
    `inspect.layers` are `inspect.widget_tree`, `inspect.render_tree` and `inspect.layer_tree`,
    `motion.set` is `clock.set`, `record.start` and `record.stop` are `recording.start` and
    `recording.stop`, `run.reload` is `app.reload`, `semantics.act`, `semantics.locate`,
    `semantics.read` and `semantics.announcements` are `element.perform_action`,
    `element.locate`, `window.snapshot` and `window.announcements`, `session.launch` is
    `app.launch` and `windows.list` is `window.list`.
  - Events: `frame`, `input`, `semantics`, `announcement`, `gap`, `record`, `record_native` and
    `reload` are `window.frame`, `input.entry_added`, `window.snapshot_changed`,
    `window.announcement_added`, `events.gap`, `recording.row`, `recording.native_line` and
    `app.reloaded`; `window` with its `opened` flag is `window.opened` and `window.closed`.
    An event filter names its event as `event`, not `kind`.
  - Types and fields: `MotionParams`, `MotionRequest` and `MotionState` are `ClockParams`,
    `ClockRequest` and `ClockState` in `flui_protocol::clock`; `BuildReportParams` is
    `BuildStatusParams` in `flui_protocol::overlay`; the module `capture` is `window`, where
    `CaptureParams` is `ScreenshotParams`, the schema publishes `Screenshot` (once `CaptureMeta`)
    and `WindowList` is `Windows`; `EventKind` is `EventName`; `ScrollUntilParams` is
    `ScrollUntilVisibleParams`; the marker types follow their methods (`ElementLocate`,
    `WindowSnapshot`, `AppReload`, …);
    `Matches::truncated` is `Matches::omitted`; `MethodRow::verb` is `MethodRow::member` and
    `Event::kind` is `Event::name`.
  - The tier `session` is `control`.
- **`flui-testing`**: the verbs of `flui_testing::tester::Tester` follow their methods:
  `enter_text` and `try_enter_text` are `type_text` and `try_type_text`, `semantics` is
  `snapshot`, `inspect_widgets` and `inspect_render` are `inspect_widget_tree` and
  `inspect_render_tree`.
- **`flui-cli`**: `flui mcp` calls the methods under their new names. Its seven tools keep their
  `flui_*` names until the tool list is generated from the method table
  ([ADR-0403](/docs/adr/ADR-0403-a-protocol-method-is-named-for-its-subject-or-its-instrument.md)
  §7). `flui run --json` keeps its own event names, `run.reload` among them.
- **`flui-driver`**: a trace records the OS lane's capture as `os.screenshot`, and a trace
  recorded under protocol 0.41 is refused by replay, as one of any other protocol is.
