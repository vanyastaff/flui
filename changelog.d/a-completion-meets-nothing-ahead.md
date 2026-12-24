### Added

- **`flui-interaction`**: `TextInputHandle::ensure_serving` says whether a store of the presentation still takes
  locks: while the presentation is open, and for the work it had accepted when it closed.
- **`flui-testing`**: version 5 of the text store kit checks that a store counts the grants that wait in it.

### Changed

- **Breaking:** **`flui-platform`**: `TextStore` has a new required method, `pending_grants`: how many accepted
  grants wait in the store. The owner of the text input asks it to know whether the store is owed a run.

### Fixed

- **`flui-interaction`**: a field that loses the input while it composes keeps the word as text also where an
  observer of its text, or a grant queued in it, panics at that moment. The word stayed open in the field that was
  left, and on Android a commit the field had accepted waited in it with nobody to run it (#4349, #4360).
- **`flui-interaction`**: a grant that panics no longer holds back the ones queued behind it, nor those of other
  fields, until the next frame, nor the commit behind it where the window closes.
- **`flui-widgets`**: a word whose commit waits in an `EditableText` is written when the window closes. The field
  refused every edit from the moment its window began to close.
