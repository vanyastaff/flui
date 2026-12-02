### Fixed

- **`flui-rendering`**: a semantics change inside a boundary costs the same on any tree size.
  Each assembly cleared a set the first full pass had grown to the whole tree, and found a
  child's place among its siblings by scanning them; a label change over 5 000 rows ran 2.4
  times the instructions it ran over 500, and now runs the same.
