### Added

- **`flui-painting`**: `BorderStyle::Dashed` and `BorderStyle::Dotted`, whose pattern is fitted so that each corner is
  whole and a round border has no seam, for the sides of boxes and of tables
  ([ADR-0628](/docs/adr/ADR-0628-the-dashes-of-a-border-are-fitted-to-its-sides-and-a-gradient-is-of-the-whole-border.md)).
- **`flui-painting`**: `BoxDecoration::border_gradient` draws a border in a gradient, under a radius and in a circle too.
  It blends with another gradient and with a border of one colour.
