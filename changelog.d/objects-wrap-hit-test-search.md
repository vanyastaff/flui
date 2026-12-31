### Changed

- `RenderWrap` declares `RenderBox::HIT_TEST_STAYS_IN_SIZE` and searches where its children start across the runs in a hit test, entering O(1) children per hit test instead of scanning every child.
