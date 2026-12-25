### Changed

- `Canvas::draw_drrect` keeps a corner of its inner shape that a band leaves of a corner of the outer
  one, where it is longer than a side of the inner shape: the side cuts its arc. A ring in a box with
  a corner longer than half a side is one instance, where it was the path of the difference of two
  contours.

### Fixed

- A border keeps its width inside a corner as tall as its box (the top corners of a tab), where the
  hole's arc was scaled to the hole's height and left the border thinner. The inset shadow under it
  follows the same edge.
