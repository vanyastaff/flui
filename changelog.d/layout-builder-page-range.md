### Fixed

- **`flui-widgets`**: a page that comes to hold a `LayoutBuilder` in a box of a fixed size can be
  scrolled to its new end at once. It kept its old end until something else laid it out again.
- **`flui-rendering`**: a scroll offset restored into a page with a `LayoutBuilder` in it is no
  longer clamped when the page is laid out again before the builder has run.
- **`flui-rendering`**: a scroll offset restored into a page with a row aligned on a baseline inside
  a box of a fixed size around such a `LayoutBuilder` is no longer clamped.
