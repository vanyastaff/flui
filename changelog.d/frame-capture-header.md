### Added

- `CaptureHeader` says the platform whose conventions the window follows (`platform`), whether
  the application was settled (`settled`) and the step of the tester's journal the capture
  followed (`step`); `FrameCapture::write` prints them in `header.txt` and `try_read` reads
  them back. `try_read` refuses a header that is not a regular file
  (`CaptureReadError::HeaderNotFile`).
- `TargetPlatform::ALL`, every platform, and `TargetPlatform::from_name`, the platform
  `as_str` names.
