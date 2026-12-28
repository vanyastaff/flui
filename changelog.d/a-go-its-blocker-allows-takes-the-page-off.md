### Fixed

- **`flui-widgets`**: a `go` that a `NavigationBlocker` lets through takes the page off the screen
  even when the blocker blocks a pop. The blocker was asked a second time, as of a pop, and the
  page stayed over a stack that no longer held it.
- **`flui-widgets`**: a `NavigationBlocker` holds an edit made while a dialog or a menu is open
  over its page, unless a navigator around the `Router` holds that dialog. It was not asked, and the
  page left with the work it had to keep.
