### Fixed

- **`flui-native`**: on the X11 host, a key IBus or Fcitx5 sends the window itself (`ForwardKeyEvent`, `ForwardKey`) is typed into it instead of dropped, so an engine that answers a key by forwarding it (a converted key, a key let through after it was taken) types it.
