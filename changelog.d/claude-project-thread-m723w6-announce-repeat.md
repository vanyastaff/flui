### Fixed

- **`flui-semantics`**: an announcement that ends in a zero-width space, made while the node shows the same text marked as a repeat, is spoken and leaves the queue; it used to stay pending and keep the owner asking for a flush.
