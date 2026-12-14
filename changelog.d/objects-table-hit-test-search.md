### Changed

- `BoxHitTestContext::try_hit_test_children_in_sequence` searches a contiguous child range along an axis when the walk lent laid-out child rects (ADR-0440).
- `RenderTable` declares `RenderBox::HIT_TEST_STAYS_IN_SIZE` and binary-searches its row tops and candidate row ranges in `hit_test`, entering O(1) cells per hit test instead of scanning every cell.
