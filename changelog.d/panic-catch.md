### Added

- **`flui-foundation`**: `panic::catch` runs a closure contained and returns its value or a
  `CaughtPanic`, which always holds the payload: `raise` resumes it, `text` and `payload` read it,
  and dropping it destroys the payload under containment. `FirstPanic::into_caught` and
  `From<CaughtPanic> for FirstPanic` move a panic between the two.
