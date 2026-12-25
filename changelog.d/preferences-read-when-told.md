### Changed

- On Linux a change of the system's preferences is read from the Settings portal in one call and reaches the application whole: a change of theme that sets ten settings costs two calls instead of seven to nine for each of the ten, and no frame sees half of it. The portal's `Read` and `ReadOne` are no longer called.
- In a browser an owner turn asks for the preferences only after the browser said that something changed, instead of on every turn.

### Fixed

- In a browser `SystemPreferences::text_scale` is the reader's text scale and no longer the page's root font size: a page with `html { font-size: 62.5% }` drew at 0.625 of the size it asked for. A change of the browser's font size, or of a phone's text scale, reaches a running application.
- On Linux with two portal backends that know one setting, the preferred backend's value is taken, as the portal documents.
