### Changed

- **`flui-rendering`**: while a screen reader or an agent reads a window, a long page that scrolls has the
  rows no edge of the window cuts taken sixteen at a time instead of one by one. A scrolled frame of a page
  of 2 000 rows takes 5.1 million instructions instead of 12.4, one of 200 rows 1.1 instead of 1.7
  ([ADR-0483](/docs/adr/ADR-0483-an-unchanged-subtree-keeps-its-semantics-nodes-and-a-move-is-its-containers-transform.md)).

### Fixed

- **`flui-rendering`**: a row that came to hold a node of its own while the rest of the page stood still is
  read with that node cut at the window's edge once it scrolls there; the row alone was cut.
