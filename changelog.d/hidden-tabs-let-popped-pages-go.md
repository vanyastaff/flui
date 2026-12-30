### Fixed

- A page popped as its tab goes out of sight leaves `Branches` in that frame: it stayed mounted, with all it
  held, until the tab was shown again.
- `RouterHandle::go` to a tab, from tabs that stand over another page, keeps the pages of every tab as they
  were: the shell was built again, and scroll positions and unsaved state were lost.
- A system Back that comes before the build of a tab whose stack was replaced takes the new page, and not one
  of the stack that left.
