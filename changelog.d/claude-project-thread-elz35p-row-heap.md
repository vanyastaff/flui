### Changed

- The element tree, the render tree and the record of inherited reads grow by a page of 256 entries instead of doubling. A dashboard of 3 000 table rows holds 77 MB of heap where it held 87, and asks the allocator for 87 MB to start where it asked for 131.

### Removed

- `ElementTree::with_capacity` and `RenderTree::with_capacity`. A tree grows by a page and copies nothing to do it, so there is nothing to reserve; use `new`.
