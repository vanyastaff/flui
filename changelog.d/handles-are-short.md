### Added

- **`flui-driver`**: `Driver::windows_once_shown` lists the app's windows as `windows` does, and the first look
  of a session holds out for an app that has yet to show one, as `main_window`'s does.
- **`flui-protocol`**: `window.list` says that an app is `starting` while it has shown no window.

### Changed

- **`flui-protocol`**: protocol 0.65. A handle of an element or a window is written as its place, `e12`, and
  behind a dot which of the things that stood in the place it is, where that is not the first, `e12.3`. It
  was one number of ten digits, `e4294967307`, in every line a model or a person reads. A region a render
  object marks inside itself, such as a link in a text, is `e12r`.
- **`flui-protocol`** (`BREAKING`): `ElementId` and `WindowId` are made with `nth`, for a backend that counts and
  reuses no number, or with `from_u64` from a FLUI id's packed number, which `as_u64` gives back and which
  has a generation. `new` and `get` are gone.
- **`flui-driver`**: a trace is of format 2, since it holds handles, and one of another format is refused:
  record it again.
- **`flui-cli`**: a `flui drive` command, a `flui mcp` call and `flui perf` that name no window wait for the first
  window of an app that has just started, 10 seconds at most, where they were refused with "no window with
  content yet".
