### Changed

- **`flui-interaction`**: `FocusNode::children` answers an iterator over the children as they stand, where it answered a `Vec`: `node.children().collect::<Vec<_>>()` is the old form. A walk of the focus tree asks nothing of the heap for a node of up to four children, so closing a page takes a sixth fewer allocations.
