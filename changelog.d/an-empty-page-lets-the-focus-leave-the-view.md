### Fixed

- **`flui-interaction`**: Tab, and an arrow, from a scope with `TraversalEdgeBehavior::LeaveView` and nothing in it to
  focus releases the focus. The focus stayed on the scope, and the keyboard could not leave the view.
- **`flui-interaction`**: a scope that held the focus while it waited for its first field, and was left, does not take
  the focus back when the field comes, until the focus is given back to the scope itself. Nor does it hold the focus beside a field that could have it, where the field
  came before the scope was put in the tree.
