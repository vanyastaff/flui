### Changed

- **`flui-engine`**: the shadows of paths that one render pass shows are drawn in three passes together, where each took four
  of its own, and those of one path at the same place in a pixel are drawn once. That is most often every one of a
  page. A pane of glass or another blend mode between two of them parts them, and one that a mask cuts keeps passes of its
  own. A blurred, tinted or otherwise filtered subtree no longer ends the render pass of what is drawn around it, unless a
  mask cuts it.
