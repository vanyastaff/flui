### Changed

- `RenderGrid` declares `RenderBox::HIT_TEST_STAYS_IN_SIZE` and binary-searches its committed row intervals and each candidate row's horizontal child range in `hit_test` when children have single-row spans, stay inside their cells, and appear in row-major order, entering O(1) children per hit test instead of scanning every child.
