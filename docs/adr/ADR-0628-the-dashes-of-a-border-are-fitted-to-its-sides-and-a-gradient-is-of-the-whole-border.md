# ADR-0628: The dashes of a border are fitted to its sides, and a gradient is of the whole border

- **Status:** Implemented (2026-12-31)
- **Date:** 2026-12-31
- **Related:** [ADR-0425](ADR-0425-content-snaps-to-the-device-grid-in-its-rest-frame-and-a-transform-states-whether-it-is-moving.md) §5 (the widths of a border)
- **Sources:** [CSS Backgrounds and Borders 3](https://www.w3.org/TR/css-backgrounds-3/) §4.2 and §5;
  Flutter's `BorderStyle` (`solid` and `none` alone)

## Context and problem statement

A border was solid or absent. A drop area, a coupon or a selected cell is drawn with dashes or dots, and a card may
have a border that goes from one colour to another. An application had to draw either over the box with a painter of
its own, where the widths a border resolves to at a device pixel ratio (ADR-0425) and its place in an animation were
lost.

CSS leaves the pattern to each browser, with the wish that corners look alike, and gives a gradient to a border by
`border-image`, which ignores the radius of the box. Where does each dash lie, and what is a gradient laid over?

## Decision drivers

- A corner looks like the other three, and a ring has no place where a dash is cut.
- A box takes the same room and the same clip whatever the style of its border.
- A decoration without them costs what it did.

## Considered options

1. Two styles of `BorderStyle` whose pattern is fitted to each side, and one gradient of a decoration's border.
2. A dash pattern an application writes in a side, laid from the start of the side.
3. A shader in each `BorderSide`.

## Decision

Chosen: option 1.

### §1. `Dashed` and `Dotted`

A dash is twice as long as the side is wide, three times below three logical pixels. A dot is round and as wide as
the side. A gap is as long as a dash or a dot, and is then stretched or shrunk so that a whole number of them fills the
line, all alike. A line with no room for a gap is solid.

- Under four round corners, and as a circle, four sides alike are one closed line along the middle of the band, which
  begins and ends with half a gap.
- Otherwise each side is a line of its own. In a square corner a horizontal side has a whole dash and the vertical
  one a gap after it. In a round corner two sides meet half way, each with half a gap. A side with no neighbour ends
  with a dash.
- A line between the cells of a table begins and ends with half a gap, so it goes on in step in the next table.

Where one side of a border is broken, the solid ones beside it are strokes too, each as wide in the round corner
as along the side. A stroke that may leave the outer edge in a corner, as in an oval one, is cut by that edge.

A border whose sides lie on one another, for want of room, is drawn whole. A straight side of thousands of dashes is
several lines, since the engine lays out 4,096 dashes in one and draws a longer one solid. One of more than 256 lines,
half a million dashes, is solid: a list of any length is to record no more than those.

Dashes stand on whole device pixels where the solid border does. The engine fits a dashed line parallel to an axis and
the dashed stroke of a rounded rectangle, and stretches the pattern as the line is stretched, so one that closed still
does. This extends the rows "Line" and "Stroke of a rectangle or a rounded rectangle" of ADR-0425 §4. Sides that
differ under a radius are paths and stay between pixels (`docs/gaps.md`).

### §2. The gradient of a border

`BoxDecoration::border_gradient` takes the place of the colours of all sides that are drawn. It is laid over the box
as the gradient of the fill is, so a gradient that fills one box and borders another reads the same on both. It
is drawn in the band of the border, under a radius and in a circle too.

### §3. Between two borders

Two styles that both draw change places half way, since a dash cannot be part of a line. A side that comes from nothing
grows in its own style. A gradient blends with another, and from the one colour of a border without one; from a border of
several colours it comes half way.

### Consequences

- Good, because insets, damage and hit tests read the widths of the sides and know nothing of the styles.
- Good, because a border of dashes is one line as a ring, and four of any common length otherwise.
- Bad, because a pattern of an application's own (long and short in turn) is still drawn with `Paint::with_dash`.
- Bad, because the dashes of a side that grows move as they are fitted anew.
- Bad, because a round border of more than 4,096 dashes is drawn solid, and a straight side of more than half a million.
  The engine, which knows what shows, could cut the dashes in view alone.
- Bad, because a table laid out row by row fits the dashes of its outer sides in each row, which begins and ends with a
  dash, so two of them meet between rows.

### Confirmation

- `broken_border`: `a_line_ends_as_it_is_told_to_and_its_gaps_are_alike`, `a_line_with_no_room_for_a_gap_is_whole`.
- `broken_border_readback`: what each form inks, on the pixels, at fractional ratios and places too.
- `decoration_unit`: `a_long_broken_side_is_drawn_in_parts`, `a_broken_border_needs_room_for_its_sides`.

## Pros and cons of the options

### Option 2: a pattern in the side

- Good, because it draws any pattern.
- Bad, because a side is `Copy` and a pattern is a list, and a pattern that is not fitted cuts a dash in a corner.

### Option 3: a shader in each side

- Good, because each side has a gradient of its own.
- Bad, because every side of every table cell would hold it, and one gradient around a card is four that have to agree.
