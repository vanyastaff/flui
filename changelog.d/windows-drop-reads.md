### Fixed

- **`flui-native`**: on Windows a drop's data from another application is read off the owner thread, so a slow source holds no window. The read is given up after five seconds with `TimedOut`, a source that is busy is asked again, and at most four sources are read at once.
- **`flui-native`**: a drop on Windows, of a drag of the application's own too, answers its source once the target is done with it, unless the source serves on (`IDataObjectAsyncCapability`), which is told when the drop is done and how.
