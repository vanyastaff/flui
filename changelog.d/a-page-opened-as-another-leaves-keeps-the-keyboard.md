### Fixed

- **A page opened as another leaves keeps the keyboard** (`flui-widgets`): one pushed by a
  `PopScope` callback, or by a control the focus returns to, takes the focus. The route the pop
  uncovered took it back, and the keys went to a covered page.
