### Changed

- `SemanticsTree::mark_all_clean` in `flui-semantics` keeps the dirty set's room while it holds at most 256 ids, so a frame that changes a few semantics nodes marks them without allocating a new set; a set grown past that by a full republish is let go. A semantics change of one node costs one allocation per frame less (`semantics_change_small`: 32 → 24 allocations, 1784 → 1368 bytes over 8 frames).
