### Fixed

- A page popped as its tab goes out of sight leaves `Branches` with no exit: it stayed mounted, with all it
  held, until the tab was shown again.
- `RouterHandle::go` to a tab, from tabs that stand over another page, keeps the pages of every tab as they
  were: the shell was built again, and scroll positions and unsaved state were lost.
- A system Back that comes before the build of a tab whose stack was replaced takes the new page, and not one
  of the stack that left.
- A page `RouterHandle::go` adds under another one no longer takes the keyboard by its `autofocus` when it
  is built after the page on top has settled.
