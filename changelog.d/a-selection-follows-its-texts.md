### Fixed

- **`SelectionArea`**: texts that change places under a selection of several are highlighted as a copy takes them. Each
  kept the highlight it had, so the two disagreed.
- **`SelectionArea`**: a drag goes on when the text it began in leaves and the ends of the selection are in other texts.
  It selected nothing more until the button was let go.
- **`SelectionArea`**: an end that new words leave inside a character stands before it for the highlight and the keys, as
  it did for a copy. Part of the character was highlighted, and the first step back moved nothing.
- **`SelectionArea`**: a touch handle follows the end of the selection when new words leave nothing selected of its text,
  and goes back when later words do. It stayed under a text the selection no longer ended in.
- **`SelectionArea`**: when the text of one end leaves as the others change places, that end moves to the side it was on.
  It could go to the other side and drop what was highlighted.
