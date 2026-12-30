### Changed

- **`flui-rendering`**: a change inside a clip, such as hovering one row of a list, no longer paints
  the rows beside it. A row whose subtree is plain drawing and owes no paint is taken as it was
  ([ADR-0617](/docs/adr/ADR-0617-a-repaint-takes-a-clean-subtree-from-the-content-it-replaces.md)). A
  render object whose drawing changes has to mark itself for paint, as before; one that did not was
  repainted along with a changed neighbour, and is not now.
