### Fixed

- **`flui-widgets`**: a `PageView` or another scrollable that a press stopped mid-motion settles on
  its page when the press ends, also when a gesture setting, a scroll behavior or another
  dependency changed while the press was down. It stayed between two pages.
