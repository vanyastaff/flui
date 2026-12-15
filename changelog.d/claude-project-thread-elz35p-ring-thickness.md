### Changed

- The built-in focus ring's inner white band is 3 px wide, so on a control of at least 24 by
  24 px either band alone covers the area WCAG 2.2's focus appearance (2.4.13) asks for, over
  any fill. Material's `focus_ring` takes the same widths.
- The ring a paragraph draws around a focused link reaches 5 px outside its glyphs (was 3 px),
  so it can cover the edge of a neighbouring word or line.
