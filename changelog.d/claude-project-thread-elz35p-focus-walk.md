### Changed

- **`flui-interaction`**: `FocusNode::children` answers an iterator over the children as they stand, where it answered a `Vec`: `node.children().collect::<Vec<_>>()` is the old form. Up to four children are listed without an allocation.
