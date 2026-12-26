### Fixed

- **`flui-interaction`**: the ancestors of a focused node hear that they lost the focus when the node
  is removed, and both parents hear when it moves between them. A focused node that moves under a
  parent whose descendants cannot take focus gives the focus up. `FocusNode::adopt_node` attaches a
  node that comes from a tree without a manager.
