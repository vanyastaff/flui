### Fixed

- A repaint of a parent with many children no longer asks the heap for a buffer sized by them: children painted first to last share one splice marker in the parent's paint fragment. Hovering a navigation item beside a table of 3 000 rows asks for 211 778 bytes, as beside one of 300, where it asked for 5 MB.
