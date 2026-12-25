### Added

- **`flui-painting`**: `Path::try_from_svg` reads SVG path data, the `d` of an SVG `path`: an icon exported from a
  design tool is one string in place of its `move_to`, `line_to` and `cubic_to` calls. It takes every command of SVG 2,
  arcs and packed flags included, and a string that does not read is a typed `SvgPathError`.
  `Path::to_svg` writes a path as data that reads back as the same curves.

### Changed

- **`flui-painting`**: an arc in an `SVG ` glyph of a font is one cubic for each quarter turn or less, within 0.03%
  of its radius, where it was within a tenth of a unit of the glyph; one with a radius under 0.00001 is scaled up
  until it reaches, as SVG has it, where it was a line, and one between equal ends draws nothing.
