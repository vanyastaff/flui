### Changed

- `RenderWrap` declares `RenderBox::HIT_TEST_STAYS_IN_SIZE` and binary-searches its committed cross-axis run intervals and each candidate run's leading children in `hit_test`, entering O(1) children per hit test instead of scanning every child.
