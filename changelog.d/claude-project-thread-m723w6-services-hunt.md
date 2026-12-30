### Fixed

- **`flui-system`**: on Linux a file dialog closed by Escape or by its title bar answers a cancel
  rather than an error, on GNOME 45 and GTK portals of that age.
- **`flui-system`**: `Launcher::open_path` opens a document whose file has an execute bit, as every
  file of an exFAT or NTFS drive does; a program is still refused.
- **`flui-system`**: on Windows a path written with `/`, and one `std::fs::canonicalize` answered,
  is revealed, moved to the trash, shared and opened in by a file dialog.
- **`flui-native`**: files copied in Explorer, in the Files application or as a link in Safari read
  as `text/uri-list`, and a list of files FLUI copied pastes into Explorer; on macOS and iOS that
  holds for a list of one.
- **`flui-native`**: markup copied or dragged on macOS and iOS keeps every letter past ASCII in the
  application it is pasted into.
- **`flui-native`**: on Windows a request to a server that asks for a client certificate, and
  answers without one, no longer fails with `HttpError::Tls`.
- **`flui-native`**: in the browser a screen reader's click on the text of a card that is pressed as
  a whole presses the card.
- **`flui-native`**: a browser's screen reader is told a control's value beside its label, an
  invalid field and its error, a placeholder, a tooltip, a cell's place in a table, a column's sort
  order, a text's language and a list that takes several choices.
