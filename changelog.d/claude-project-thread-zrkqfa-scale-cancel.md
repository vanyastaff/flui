### Fixed

- **`flui-interaction`**: a contact that moves and is cancelled in one pointer frame starts no scale,
  where `ScaleGestureRecognizer` reported a start, an update and a cancel. Neither does a contact that
  a competitor wins in that frame, which also took the other finger of the pinch from its contest. A
  callback that fails while the moves of a frame are settled no longer costs the recognizer the change
  that came after them: a finger that lifted is not counted by the next gesture.
