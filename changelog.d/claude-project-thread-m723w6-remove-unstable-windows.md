### Removed

- **`flui-app`**, **`flui`**: the `unstable-windows` feature with `open_window`,
  `open_secondary_window` and `WindowPolicy`. A window beyond the first is opened through
  `flui::view::Windows`, which `LifecycleContext::windows`, `on_ready` and `on_open_files` hand
  out, and the `OpenWindow` it returns owns the window (ADR-0446). `AppWindowError` loses
  `AdmissionClosed`, `NoOwnerLoop` and `UnsupportedPolicy`, which only those functions returned,
  and `WindowRequest` describes only the main window `request_show_main_window` shows. The
  `two_windows` example opens its windows through `Windows` and needs no feature.
