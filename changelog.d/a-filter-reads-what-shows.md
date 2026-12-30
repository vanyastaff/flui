### Fixed

- **`flui-engine`**: a `ShaderMask` under a scale or a turn no longer blanks the frame. At some scales the
  way back through the map was off by its last bit, the map was refused, and the whole frame with it.
- **`flui-engine`**: a blur that carries its edges on (`TileMode::Clamp`, `Repeat`, `Mirror`) and a program
  filter's `uv` go by what shows inside the layer. A text or a pane of glass hidden whole by a clip was counted in
  some frames and not in others, so the picture changed between two frames of the same page.
- **`flui-engine`**: the edge of an arc on a stretched oval is the same whether the page is drawn whole or in
  part.
