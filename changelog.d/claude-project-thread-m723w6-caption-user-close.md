### Fixed

- The drawn caption close button asks the window to close as the user, so a close guard and the application's close-request handler see `CloseReason::User`, as for the native title bar's button.

### Added

- `WindowHandle::request_user_close` asks a window to close as the user, for a control the user pressed; `WindowHandle::request_close` still asks as the owner.
- `flui_platform::CloseAsker` names who asked in `WindowControl::request_close`, which now takes it.
