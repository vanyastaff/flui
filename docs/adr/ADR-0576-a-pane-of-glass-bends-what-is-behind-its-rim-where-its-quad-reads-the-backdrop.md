# ADR-0576: A pane of glass bends what is behind its rim where its quad reads the backdrop

- **Status:** Implemented (2026-12-29)
- **Date:** 2026-12-29
- **Related:** [ADR-0230](ADR-0230-backdrop-groups.md)
  (the runs panes of a group share, and the pass a pane is drawn in),
  [ADR-0447](ADR-0447-a-subtrees-filter-and-its-group-blend-are-paint-effects.md)
  (the lengths of a filter under a transform)

## Context and problem statement

A `BackdropFilter` blurs what lies behind a pane. Glass also refracts: its rim is a lens, which shows
what lies further inside, squeezed and turned over, with the colours a little apart, and returns light
along its edge. Apple made that the look of its systems in 2025 (Liquid Glass), and packages imitate it
elsewhere. Those read for this decision work in a fragment program over a copy of the backdrop: `liquid_glass_renderer`
for Flutter copies the backdrop for each independent layer, holds at most 16 shapes a layer and runs on Impeller alone;
`Prismal` for Android takes the normals from differences of a distance field and reads the backdrop three
times, for red, green and blue.

A page of cards of glass draws in FLUI with one blur and in the pass of what lies on the cards
(ADR-0230). Where does the lens go so that it stays so, and what does it read?

## Decision drivers

- A lens adds no pass, no texture and no copy, and panes of a group go on sharing the run of their blur.
- The bend follows the shape of the pane exactly, without the steps and creases of a sampled distance field.
- A squeezed rim shows no crawling of single pixels when the page scrolls under it.
- WebGL2 is a target: no compute stage, no storage buffer.

## Considered options

1. The lens belongs to the pane, and the quad that shows the pane reads through it.
2. The lens is an `ImageFilter`, a step after the blur.
3. A fragment program of the application, as elsewhere, over a `BackdropFilter`.
4. The rim as a mesh whose vertices are moved, the backdrop read once a pixel.

## Decision

Chosen option: 1, because it is the only one under which a lens costs only the pixels of the pane.

**§1 The model.** `GlassLens` is a property of a `BackdropFilterLayer` and of the widgets over it: the
radii and the curve of the corners (circles, or superellipses of the fourth degree), the width of the bevel,
the depth, the dispersion and a `RimLight`. A bevel that is not stated is a fifth of the pane's shorter side and at most 20,
so that a line of text behind a low pane stays legible, and a depth that is not stated is 1.8 widths of the bevel. A corner is cut to half of a side on its own, so each point of a
pane belongs to the corner whose sides it is nearest to. A pane with a lens is cut to that shape and
composited over what is there, whatever its blend mode: a bent copy lies over other pixels than its own.

**§2 The bend.** The bevel is a quarter of a circle. A point `d` inside the edge reads `depth · (1 − √(t(2 − t)))`
further inside, `t = d / bevel`, straight in from the edge; where the flat begins the bend and its
slope are none. It is a curve after glass and not Snell's law: under a bevel twice as thick as wide of an index of 1.5 the
bend at the edge is alike, that half way in is 0.24 of it and here 0.13, and it ends in a crease where the flat begins. The bevel is held to half of the shorter side, and the depth to what keeps the furthest read
of the furthest colour there, and a read ends at the box of the pane on the screen, so nothing is read from
outside it. What a partial frame redraws is therefore what it was: a change behind a pane redraws the whole of
its box. Lengths grow with the map of the pane; under an uneven one the bevel and the depth are those of the
even map that keeps its area.

**§3 The edge.** Distance and direction come from the shape a clip of that form has in the table of clips
(`ClipSlot`): the norm of its corner and the gradient of it, for circles and superellipses. A lens takes
corners and slopes that slot refuses as too sharp to cover a pixel by; a mask then cuts the pane. The normals of a
shape with small corners break along its diagonals. The direction is taken from the same shape with
corners as round as the bevel is wide, which agrees with it along the sides and has no break. The light takes it with corners as round as the light is wide where
that is wider, and the bend does not.

**§4 The reads.** The flat part takes one. A bent pixel shows a stretch of the backdrop, longest at the
edge; eight reads are spread from the near end of the stretch of red to the far end of that of blue, and
each colour takes them by the part of its own stretch they cover. Where the three lie together within a
pixel, one read answers.

**§5 The light.** It comes from a direction fixed on the screen, and the rim returns it by the square of
how far it faces it, 0.45 of that on the far side, over the width of the light.

**§6 Where it is drawn.** The lens is in the instance of the quad, and its shape is an entry in the
segment's table of clips, beside the one that cuts the pane. A pane the pass of its neighbours cannot take
(the table is full, nothing follows it) is a segment of one quad with the same pipeline, in a pass of its own.

### Consequences

- Good, because a pane with a lens takes the passes and textures of one without, in a group too.
- Good, because the lens can move: its numbers are instance data, and no kept texture depends on them. A
  `LensTrack` moves them with no frame of the tree (ADR-0439 §2).
- Bad, because a corner longer than half of a side is cut where an `RRect` whose opposite corner is short keeps
  it: a decoration with those radii has another outline than its glass.
- Bad, because the filter covers the whole pane where a clip shows a sliver of it: the rim may show what the
  clip hides. The number of passes and textures is that of a flat pane, their size is not.
- Bad, because on a translucent surface, such as an opacity group or a transparent window, the page stays
  visible under its bent copy, as it does under a blurred one, and here the two do not lie on each other.
- Bad, because text behind a lens is drawn in shades of grey, not in the stripes of the display.
- Bad, because a pixel of the rim takes up to eight reads of the backdrop; a pane has them along its edge
  alone.
- Bad, because two panes do not flow into each other as they near, as they do on iOS: the shape is one
  box with round corners.
- Neutral, because the lens bends the backdrop only: what lies on the pane is not bent.

### Confirmation

- `crates/flui-engine/src/tests/lens_readback.rs` reads the pixels of lenses of both curves against a
  model in `f64` that takes the mean of the stretch each pixel shows: corners that differ, lengths held to the pane,
  a pane grown and one squeezed; a turned pane against an upright one, one drawn in the
  pass of its neighbours against one in its own and one under two clips, the light, and the passes of a group.
- `a_box_under_glass_repaints_the_rim_that_bends_it` holds the partial frame.
- `track_damage_readback.rs` holds a tick of a moving lens to a full frame.
- `text_stripes_readback.rs` holds that text a lens reads has no stripes.
- `warm_up_tests.rs` draws a lens in each kind of pass and builds no pipeline.

## Pros and cons of the options

### 1. The lens belongs to the pane

- Good, because its cost is that of the pixels it covers.
- Bad, because the lens cannot be followed by another filter, or be put on content that is no backdrop.

### 2. The lens is an `ImageFilter`

- Good, because it composes with every other step.
- Bad, because it takes a pass and a texture for each pane, and the chain holds the box of the pane, so no
  two panes share a run.

### 3. A fragment program of the application

- Good, because the framework takes on nothing.
- Bad, because it costs what option 2 does, and each application writes the edge, the reads and the clip anew.

### 4. The rim as a mesh

- Good, because the fragment stage reads once.
- Bad, because where the rim squeezes the backdrop one read a pixel skips over lines of the page, which
  then flicker as it scrolls.

## More information

- [liquid_glass_renderer](https://pub.dev/documentation/liquid_glass_renderer/latest/), its limits and settings.
- [Prismal, technical notes](https://raw.githubusercontent.com/styropyr0/Prismal/master/TECHNICAL.md).
