### Fixed

- **`flui-native`**: on Windows an application's windows keep drawing while a drop waits for
  another application's data, also when that application is busy with an earlier request. What the
  user does with the pointer and the keyboard waits in the queue until the drop has returned.
- **`flui-native`**: on Windows a drop's source that refuses calls for a moment is asked again
  whether it serves its data past the drag, instead of being taken for one that does not.
- **`flui-native`**: on Windows a request to quit made during a drag the application started, or
  while a drop waits for its data, ends the application once that is over; it could be lost.
