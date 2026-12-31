### Added

- A window whose GPU device was given up gets its picture back by itself: the host tries for another
  device on a delay from four seconds to about four minutes, seven times, and at once when the user
  presses, types, resizes or shows the window again. Nothing is tried for a window nobody sees.

### Changed

- `AppHandle::retry_render_device` asks the driver on a worker and no longer blocks the owner thread;
  a try that brings no device is reported as `DeviceRecovery::Abandoned` once it answered.
- Pointer input over a window whose GPU device was given up is dropped instead of being replayed when
  the picture returns: contacts under way are cancelled, and a drag from another application is over
  nothing. Keys and assistive actions are delivered as before.
