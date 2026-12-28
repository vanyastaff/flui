### Fixed

- **`flui-widgets`**: a `go` that a `NavigationBlocker` lets through takes the page off the screen
  even when the blocker blocks a pop. The blocker was asked a second time, as of a pop, and the
  page stayed over a stack that no longer held it.
