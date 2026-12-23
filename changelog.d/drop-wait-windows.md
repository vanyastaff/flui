### Fixed

- **`flui-native`**: on Windows an application's windows keep drawing while a drop waits for
  another application's data, also when that application is busy with an earlier request. The
  user's input waits in the queue until the drop has returned.
- **`flui-native`**: on Windows a drop's source that refuses calls for a moment is asked again
  whether it serves its data past the drag, instead of being taken for one that does not.
- **`flui-native`**: on Windows a request to quit made inside a move, a menu or a drag ends the
  application once that loop returns; it could be lost.
