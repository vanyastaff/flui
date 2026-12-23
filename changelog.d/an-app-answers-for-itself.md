### Added

- **`flui-protocol`, `flui-runtime`, `flui-app`**: three reads of what an application is. `app.build`
  answers its name, identifier, system, architecture and FLUI's version; `app.config` what it was
  configured with, a storage directory and each hook by kind alone; `window.environment` the
  preferences the system told the window's host, each absent where nobody observed it, beside the
  motion and the text sizing its widgets read. After a development restart that succeeds they answer for
  the application it started
  ([ADR-0403](/docs/adr/ADR-0403-a-protocol-method-is-named-for-its-subject-or-its-instrument.md)).
- **`flui-driver`**: `Driver::app_build`, `Driver::app_config` and `Window::environment`.
- **`flui-driver`**: `Launch::window_platform` has a headless window follow another platform's
  conventions, such as the Command key of macOS for its shortcuts.
- **`flui-painting`**: `TextSizing::kind` says whether a policy keeps authored sizes, multiplies
  them by one factor, or has the platform answer each.

### Changed

- **`flui-protocol`**: protocol 0.67. `Placement` has no `platform`: `window.environment` answers it.
- **`flui-testing`**: `Tester::attach` reads a window's environment when its spec names a platform,
  and `TestError::WindowMismatch` carries it.
