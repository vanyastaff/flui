### Added

- **`flui-native`**: on Linux a double click is as long as the desktop's settings say: GNOME's `double-click` and Plasma's `DoubleClickInterval`, read from the Settings portal into `GesturePreferences::double_click_interval`. The title bars of X11 and Wayland windows take it too, 400 ms where the desktop names none (500 ms before on a bar the application draws).
