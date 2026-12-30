### Changed

- **`flui-engine`**: cards that fade and hold a blur, a picture under a map or a path shadow share render passes, and what they hold
  shares its own. 24 cards with a blur or a path shadow in each are 5 render passes, were 97.
