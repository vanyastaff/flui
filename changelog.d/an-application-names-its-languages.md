### Added

- `languages` under `[app]` of `flui.toml` lists the languages an application is translated into,
  the one to fall back to first. The Android, Apple, MSIX and web packages state them, so Android 13
  and later, iOS and macOS offer the user a language for this application alone and the stores list
  them.
- `MediaQueryData::application_locales` holds them, and a `WidgetsApp`, `MaterialApp` or
  `CupertinoApp` without `supported_locales` of its own supports them in place of US English alone.

### Changed

- `WidgetsApp`, `MaterialApp` and `CupertinoApp` lay out in the direction of the language they
  resolve: right to left in Arabic, Persian, Hebrew, Pashto and Urdu. Before, an application had to
  add `GlobalWidgetsLocalizationsDelegate` for that; a `WidgetsLocalizations` delegate of its own
  still decides.
- `WidgetsApp::locale` no longer rebuilds the application when the user reorders the languages.
