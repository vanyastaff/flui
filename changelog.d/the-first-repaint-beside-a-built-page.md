### Fixed

- **`flui-rendering`**: the first repaint after a long page is built no longer looks through every row of it. A caret that blinks beside 10,000 rows took 973,749 instructions for its first four blinks and takes 306,353.
