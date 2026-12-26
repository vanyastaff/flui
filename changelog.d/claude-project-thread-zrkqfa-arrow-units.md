### Fixed

- **`flui-interaction`**: `FocusManager::focus_in_direction` treats a traversal unit as Tab does. An
  arrow from the last row of a list shorter than its box leaves the list instead of staying on the
  row, and an arrow into a list lands where its `TraversalEntry` says, not on the row nearest to it.
