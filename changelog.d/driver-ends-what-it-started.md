### Changed

- **`flui-driver`**: on Unix what an app started ends with the driver's process too, a killed one's
  included, and so do ChromeDriver, its Chrome, a build the driver runs and an `adb` stream. Before,
  only the app itself did, and on Linux alone. A command that is ended at its deadline is ended with
  what it started.
- **`flui-driver`**: `lane::send_guarded` waits the pauses of a sequence out itself, and looks for a
  person's input in the middle of them on every lane; `Lane::send` is never handed one.

### Fixed

- **`flui-driver`**: a driver stopped with Ctrl-C, `SIGTERM` or `SIGHUP`, or by the end of its
  terminal, in the middle of a tap, a drag or typing through the OS releases the keys, buttons and
  contacts it holds before it ends. They stayed down on X11, Windows and Android.
- **`flui-driver`**: what a lane pressed is released when the lane, its guard or the release panics.
- **`flui-driver`**: the Chrome lane starts on a host without IPv6, as many a container is: ChromeDriver
  does not say there which port it took, and the lane waited a minute and failed.

### Security

- **`flui-driver`**: ChromeDriver's commands answer under a path picked at random for each launch. It lists its
  sessions to whoever connects, so any process of the machine that found its port could drive the page
  and read the session's token there. Its WebSocket still opens a new session to such a process
  (`docs/gaps.md`). On Linux and macOS its Chrome listens on no port of its own.
