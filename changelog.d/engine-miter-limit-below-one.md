### Fixed

- **flui-engine**: `Paint::stroke_miter_limit` keeps SVG's and Skia's meaning, the miter's length
  from inner corner to outer tip in stroke widths. Lyon measures from the stroke's centre, so
  every limit used to keep miters twice as long as asked: a right angle at a limit of 1.2 is
  bevelled now. A limit from 0 to 1 bevels every join instead of panicking in the tessellator,
  and a negative limit bevels every join instead of failing the stroke.
