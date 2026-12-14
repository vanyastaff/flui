### Changed

- A paragraph `flui-painting` paints (`ShapedParagraph`) shares its text with the shaping it is painted from instead of copying it, so a label broken again at a new width and repainted asks the heap for no copy of its text. The shaping builds its text in one allocation as before; a paragraph of several spans joins them in room the `TextContext` keeps (up to 4 KiB, dropped by `reclaim`).
