### Changed

- **`flui-platform`**: `NativeViewEvents::leaves` is `left`, beside `focused` and `unfocused`.
- **`flui-testing`**: `ScriptedNativeView::leaves` is `leave`.
- **`flui-driver`**: `is_foreign` of a page's origin is `foreign_origin_script`: it returns the
  JavaScript expression that answers, not the answer.
- **`flui-platform`**: what a test has a scripted film or page do is a command: `ScriptedVideo::start`,
  `stop`, `drift_to` and `reach_clock`; `ScriptedPage::navigate`, `begin_navigation`,
  `finish_navigation`, `finish_opening`, `press_link` and `post_message`; `panic_next` of both.
