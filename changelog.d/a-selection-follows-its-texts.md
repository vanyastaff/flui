### Fixed

- **`SelectionArea`**: texts that change places under a selection of several are highlighted as a copy takes them. Each
  kept the highlight it had, so the two disagreed.
- **`SelectionArea`**: a drag goes on when the text it began in leaves and the ends of the selection are in other texts.
  It selected nothing more until the button was let go.
- **`SelectionArea`**: an end that new words leave inside a character stands before it for the highlight and the keys, as
  it did for a copy. Part of the character was highlighted, and the first step back moved nothing.
