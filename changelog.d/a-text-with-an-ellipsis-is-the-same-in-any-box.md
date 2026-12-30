### Fixed

- **Text**: a paragraph that ends with an ellipsis lays out the same whether it is taken to a box or
  laid out there anew. A letter wider than its box gives way to the ellipsis once the box holds one
  line, as it does in a fresh layout, letters set far over each other wrap again in a higher box, and
  the widths of its lines no longer differ by a rounding. The box measured of such a text holds a space
  that hangs at the left and a mark on a closely spaced letter, so what is drawn there is repainted
  (#5180).
