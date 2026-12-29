### Added

- **`flui-widgets`**: a text field underlines the words it finds misspelled, and its menu offers other spellings,
  "Add to dictionary" and "Ignore". The checker is the system's, with the user's languages and words: it is there
  once the application has the `system` feature. A field whose `Correction` is `Off`, one that hides its text or ever
  did, one with an `Autofill` and one that is read only are not checked
  ([ADR-0566](/docs/adr/ADR-0566-a-field-marks-the-words-no-language-of-the-user-knows-and-asks-for-other-spellings-as-its-menu-opens.md)).
- **`flui-platform`**: `text::spelling`, the contract of a spell checker: `Spelling`, `SpellChecker` and
  `SpellingCapability`, with a scripted checker in `testing`.
- **`flui-widgets`**: `WidgetsLocalizations::add_to_dictionary_button_label` and `ignore_spelling_button_label`.
- **`flui-system`**: `ScriptedSystem::with_spelling`.
