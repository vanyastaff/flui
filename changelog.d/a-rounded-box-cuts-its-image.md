### Changed

- `BorderSide::with_stroke_align(self, align)` sets the alignment of a side. It was named
  `with_stroke_alignment`; the constructor of the same name that took a colour, a width, a style and
  an alignment is gone: write `BorderSide::new(color, width, style).with_stroke_align(align)`.

### Fixed

- A border of a box or a table stands where its `BorderSide::stroke_align` says: 0 inside the box,
  0.5 centred on its edge, 1 around it, each side by itself. No painter read the field, and every
  border was drawn inside. A side that grows from no width, or shrinks to none, in a `lerp` keeps
  the alignment of the one that has a width. The child of a container is inset by the part inside
  alone.
- The image of a `BoxDecoration` with a `border_radius` is cut by the box's corners, with
  a smooth edge. It covered the whole rectangle. A circle's image, cut with a hard edge before, has
  a smooth one too.
