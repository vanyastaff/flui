### Added

- With `FLUI_TEST_CAPTURE` naming a directory, the panicking form of a tester's verb writes the
  capture of its step's frame to `<root>/<package>/<binary>/<test>/<tester>/<step>/` before it
  raises, and the step's `Diagnosis` names it (`Diagnosis::capture`, `StepCapture`) or says why
  it wrote none (`MissingName` for a name the run lacks); a `recompute` that parts writes both
  captures it compared, the second named in `TestError::Stale::recomputed_capture`. The write
  runs contained, so one that panics is `StepCapture::Panicked` and the verb still raises its own
  failure. A `try_` form's error writes none. The test's first tester empties the
  test's directory when it is mounted, and when it cannot, every tester of the test is refused
  with that reason.
- `Connection::write_frame_capture` and `FrameCaptureWrite`: the hook through which a tester
  asks its connection for the capture; a connection that reads no frame in process keeps the
  default, `FrameCaptureWrite::NoFrame`.
