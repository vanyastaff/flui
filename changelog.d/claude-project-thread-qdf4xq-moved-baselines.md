### Fixed

- **`flui-rendering`**: a part of the interface moved to another place by its `GlobalKey` lays out
  what was marked inside it before the move. A box of a fixed size between the mark and the moved
  root kept the old layout until something marked it again.
- **`flui-rendering`**: a row aligned on a baseline inside a moved part follows the line when it
  moves later at the same size of its box.
