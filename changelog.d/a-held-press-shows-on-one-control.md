### Fixed

- A press held on a button inside another control (a button in a row that opens a page) shows on the button alone; both showed it, though a release runs one.

### Changed

- **`flui-interaction`**, **`flui-widgets`**: `on_tap_down` of a detector around another that would run the tap is not called for a press that is held; it is called when that detector wins. A `Listener` observes every contact. `ArenaMembership::winning_on_release` says it for a recognizer of your own.
