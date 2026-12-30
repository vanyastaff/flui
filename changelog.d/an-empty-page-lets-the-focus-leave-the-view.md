### Fixed

- **`flui-interaction`**: Tab, and an arrow, from a scope with `TraversalEdgeBehavior::LeaveView` that holds the focus
  with nothing in it to focus releases it. The focus stayed on the scope, and the keyboard could not leave the view.
