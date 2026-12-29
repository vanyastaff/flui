### Fixed

- A press, a scroll or an OS drag that reaches a window while its render thread is always one frame
  behind is heard one frame later. It used to wait until the window stopped animating (ADR-0305 §4).
