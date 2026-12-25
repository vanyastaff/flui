### Changed

- **`flui-driver`**: on Unix what an app started ends with the driver's process too, a killed one's
  included, and so do the Chrome lane's browser, a build the driver runs and an `adb` stream. Before,
  only the app itself did, and on Linux alone. A command that is ended at its deadline is ended with
  what it started.
- **`flui-driver`**: `lane::send_guarded` waits the pauses of a sequence out itself, and looks for a
  person's input in the middle of them on every lane; `Lane::send` is never handed one.

### Fixed

- **`flui-driver`**: a driver stopped with Ctrl-C, `SIGTERM` or `SIGHUP`, or by the end of its
  terminal, in the middle of a tap, a drag or typing through the OS releases the keys, buttons and
  contacts it holds before it ends. They stayed down on X11, Windows and Android.
- **`flui-driver`**: what a lane pressed is released when the lane, its guard or the release panics.
