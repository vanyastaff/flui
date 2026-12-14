### Changed

- The text shape cache in `flui-painting` forgets a paragraph it has seen a second time in place, keeping that entry's room for the next new paragraph, so a long-running app's layouts stop freeing and allocating one table entry for every paragraph the cache takes in.
