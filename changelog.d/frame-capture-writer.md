### Added

- With `FLUI_TEST_CAPTURE` naming a directory, the panicking form of a tester's verb writes the
  capture of its step's frame to `<root>/<binary>/<test>/<tester>/<step>/` before it raises, and
  the step's `Diagnosis` names it (`Diagnosis::capture`, `StepCapture`); a `recompute` that
  parts writes both captures it compared. A `try_` form's error writes none.
- `Connection::write_frame_capture` and `FrameCaptureWrite`: the hook through which a tester
  asks its connection for the capture; a connection that reads no frame in process keeps the
  default, `FrameCaptureWrite::NoFrame`.
