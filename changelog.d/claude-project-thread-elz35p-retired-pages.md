### Added

- `PagedVec::pop` and `PagedVec::swap`.

### Changed

- The elements and render objects that left a tree wait to be freed in pages of 256 instead of one list that doubles. A click that hides 700 of 3 000 table rows asks the allocator for 3.7 MB where it asked for 9.4.
