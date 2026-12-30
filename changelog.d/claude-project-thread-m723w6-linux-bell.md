### Added

- **`flui-system`, `flui-native`**: `SystemSound::Alert` rings the desktop on Linux: the bell of the X server, or of a Wayland compositor that offers `xdg_system_bell_v1`. A provider reaches it through `ProviderContext::bell`, and a host installs it with `HostBridge::install_bell` (`flui_platform::capability::Bell`).
