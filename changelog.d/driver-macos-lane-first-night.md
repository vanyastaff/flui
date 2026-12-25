### Fixed

- **`flui-driver`**: the macOS lane asks again to bring an app to the front where macOS 26 left the first request
  at that, and takes the app's own word that it is active where the system names no process with the keys. A
  refusal says what is ahead of the app: another window, another process, or nobody.
- **`flui-driver`**: the tree read through the macOS accessibility API leaves out the text of the title bar, which
  is the frame's, as its buttons are.
