### Added

- `WindowHandle::request_user_close` asks a window to close as the user, for a control the user pressed; `WindowHandle::request_close` still asks as the owner. A guard's holds refuse a user's close where the window system asks before closing (a desktop), as for the title bar's own button.

### Changed

- `flui_platform::WindowControl::request_close` takes a `CloseAsker` naming who asked; an implementor of the trait takes the new parameter.

### Fixed

- The drawn caption close button asks the window to close as the user, so a close guard and the application's close-request handler see `CloseReason::User`, as for the native title bar's button.
