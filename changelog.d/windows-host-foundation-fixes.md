### Fixed

- **`flui-native`**, **`flui-system`**: Windows executables no longer link post-10240 `user32.dll`
  DPI functions statically, avoiding `STATUS_ENTRYPOINT_NOT_FOUND` before `main` on Windows 10
  1507, 1511 and 1607 while resolving Per-Monitor v1 and v2 entry points dynamically on newer
  builds.
- **`flui-native`**: Win32 windows and popups on one platform now share a single lazy
  `DirectComposition` worker thread and device, and windows on one owner thread share a single lazy
  pen-haptics worker thread instead of spawning two threads per window.
- **`flui-native`**: Unpackaged Windows launches with an `AppId` now set the process
  `AppUserModelID` and stamp `PKEY_AppUserModel_ID` on top-level windows (clearing the window
  property store on close), and fullscreen windows notify `ITaskbarList2::MarkFullscreenWindow` on
  enter, exit, first show and virtual-desktop uncloak so the Windows 11 taskbar stays behind them.
