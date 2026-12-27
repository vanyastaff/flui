### Fixed

- **`flui-cli`**: the line under way in `app_process`'s tail is what the end of the app's standard
  error would hand on: no line holding a lone carriage return when a line was cut at the run's
  line bound just before its `\r`, and no trailing `\r` on a line under way.
