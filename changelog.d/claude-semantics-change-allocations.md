### Changed

- **`flui-rendering`**: a semantics pass that grafts a changed subtree keeps the sets and lists
  of its plan between passes, so a steady label change takes 11 allocations a frame where it
  took 20 (`semantics_change_small`).
