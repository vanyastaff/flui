### Fixed

- **`flui-native`**: on Android and the web a deletion or an insertion inside a run of equal characters, such as the middle of a password field, edits the place the caret shows. The field's mirror shows one bullet per character, and the edit was attributed to the end of the run.
