### Added

- **`flui`**: `flui::platform` exports `ClipboardFormat`, `ClipboardAsk` and
  `ClipboardPayloadRead`, so an application reads HTML, images and links from the clipboard
  without depending on `flui-platform`.

### Fixed

- **`flui-widgets`**: a long press in an empty text field, or past its text, shows the menu
  with Paste. It showed none where a long press selects a word, as on Android.
- **`flui-native`**: on Android 15 the page follows the finger of a back swipe. The page stood
  still until the finger let go.
- **`flui-engine`**: on Adreno graphics a pane of glass bends what is behind its rim, and a clip
  with smooth corners cuts where its shape ends. The driver gave wrong numbers for the shape.
