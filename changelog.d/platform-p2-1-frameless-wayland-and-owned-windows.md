### Added
- `WindowOptions::owner` (`Option<WindowId>`) to open owned/transient top-level windows across Win32 (owner `HWND`, omitting `WS_EX_APPWINDOW`), macOS (`NSWindow::addChildWindow_ordered`), Wayland (`xdg_toplevel.set_parent`), X11 (`WM_TRANSIENT_FOR`), and headless (`HeadlessHostWindow::owner`).

### Fixed
- Wayland `WindowFrame::None` windows now honour marked `WindowMove`, `WindowResize`, double-click maximize, and window-menu chrome regions without requiring a client-drawn frame (`ContentChrome::frameless`).
