### Fixed

- A `PlainMagnifier` in `flui-widgets` that its parent lays out at another
  size than it asks for now shows the middle of the dragged end's line at its
  centre. It used to focus for the height it asked for, and showed a line half
  the difference away from the caret.
