### Added

- **`flui-foundation`**: `Matrix4::quarter_turns`, a rotation by quarter turns whose entries are
  exactly zero and one.

### Fixed

- **`flui-objects`**: a floating header whose layout is refused below it, as while its text is still
  being prepared, reveals by the scroll once when the layout is run again, not once per attempt.
- **`flui-objects`**: a pinned row of a fixed-extent list or a pinned tile of a grid stays laid out
  at its own place once the sliver is scrolled fully past.
- **`flui-objects`**: `RenderSliverFillRemaining` and its scrollable form report the extent they can
  paint, so a clip or a decoration around one no longer cuts what is scrolled into view.
- **`flui-objects`**: a stretching persistent header behind a pinned sliver no longer stretches or
  runs its stretch trigger without an over-scroll.
- **`flui-objects`**: a `RenderFractionallySizedBox` with a factor of zero answers its intrinsic
  sizes with zero, not an infinity or a NaN.
- **`flui-objects`**: a rotated box paints through an exact quarter turn, so its rectangles stay
  rectangles.
- **`flui-objects`**: a new border or row decoration of a table repaints it and lays nothing out, and
  setting a paragraph's line limit from none to zero, which means the same, does nothing.
- **`flui-rendering`**: a child moved to another parent starts at that parent's origin, not at the
  offset the former parent gave it.
- **`flui-rendering`**: a `SliverGridLayout` of no columns is read as one column, not divided by zero.
