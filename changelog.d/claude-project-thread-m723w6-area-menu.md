### Fixed

- **`flui-widgets`**: the menu of a `SelectionArea` or a text field stays open where its page has no
  `Actions` of its own: it closed a frame after it opened, as the page under it was built again.
