### Added

- **`flui-protocol`** 0.62: `input.journal` answers `last`, `counts` and `typed`: how many inputs of each kind the platform ever delivered to the window, and how much text it typed there, in UTF-16 code units. `Condition::Input` and `Condition::Typed` wait for such a count. `snapshot::TreeSnapshot` compares two reads of a window's tree on either side of the wire. `input::counting::KeyCount` says what a press and a release of a key add to the counts, for the app that keeps them and the client that expects them.
- **`flui-driver`**: an act through the OS answers `delta` and `full` readings. It dropped the request without saying so.
- **`flui-interaction`**: `text_input::WrittenText` counts the text a pull-model host writes into a window's fields itself: committed text only, a composition counted once it is committed, whoever commits it.
- **`flui-platform`**: `text::store::StandIn`, the store a wrapping `TextStoreHost` hands on in place of the application's, `TextStoreHost::commits_through`, the store the presentation commits a composition through where the host leaves that to it, and `Modifiers::is_command`, whether a key pressed with them is a shortcut.

### Changed

- **`flui-driver`**: an act through the OS learns what the app was delivered from one held wait on counts, where it read up to 4096 journal entries before every act. `may_have_run` names each kind of input, and a text by its length, with how much of it arrived.
- **`flui-semantics`**: `TreeSnapshot` left for `flui_protocol::snapshot`.

### Fixed

- **`flui-driver`**: an act through the OS waits for its input to arrive. It read the journal once, right after the OS took the input, so an app a moment behind answered `may_have_run` for a tap that ran, and one press of a double tap counted as both.
- **`flui-driver`**: text typed through the OS answers `ran` where the platform writes it into the field itself: every character on macOS, and what an input method commits on every host, password fields and line breaks included. It answered `may_have_run` for each.
- **`flui-driver`**: an act through the OS looks once more at each element its pointer lands on, right before the first event, and refuses to press where one used to be.
- **`flui-runtime`**: a `wait.until` for `window.closed`, or for the input that closed the window, is satisfied by the close. It was answered `gone`.
