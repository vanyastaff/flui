### Added

- **`flui-native`**: the `testing` kit's scripted Wayland compositor offers a touchscreen on its seat (`Offer::touch`) and plays touch points (`Step::TouchDown`, `TouchMotion`, `TouchUp`, `TouchCancel`) and touchpad pinches (`Step::PinchBegin`, `PinchUpdate`, `PinchEnd`); `wayland_scripted_touch_and_pinch` is the native Wayland host's first recording of a touchscreen and a pinch.
