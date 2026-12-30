### Added

- **`flui-widgets`**: `NativeView` shows a view of the system inside the interface, a web page, a map or a player, on the Web for
  now. What is drawn after it lies over it, a rounded clip cuts it, a scroll moves it with the page, and Tab goes through
  it. A `placeholder` stands in for it where there is none
  ([ADR-0577](/docs/adr/ADR-0577-a-native-view-lies-under-the-windows-surface-and-shows-through-a-hole-the-frame-cuts-for-it.md)).
- **`flui-platform`**: `native_view` holds what an application gives `NativeView` (`NativeViewSource`, `MountedNativeView`) and the
  one state machine every host keeps its views by (`NativeViews`); a window says whether it shows any
  (`WindowCapabilities::native_views`). The facade has the application's half as `flui::platform::native_view`.
- **`flui-interaction`**: `FocusNode::focus_cause` tells what brought the focus to a node, and `FocusCause::TraversalBack` is a
  traversal that goes back.
- **`flui-testing`**: `TestWindow::native_views` and `ScriptedNativeView` play such a view in a headless test.

### Changed

- **`flui-interaction`**: Shift+Tab and the arrows up and left focus a node with `FocusCause::TraversalBack` instead of
  `FocusCause::Traversal`; `FocusCause::is_traversal` covers both.
