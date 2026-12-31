# ADR-0630: A dash and an arrow are a pattern that the GPU lays along a line by its length

- **Status:** Implemented (2026-12-31)
- **Date:** 2026-12-31
- **Related:** [ADR-0621](ADR-0621-lines-made-ahead-lie-on-the-gpu-as-points-and-their-width-is-a-number-of-the-draw.md) (the mesh and its draw),
  [ADR-0624](ADR-0624-a-map-of-shapes-is-cut-into-meshes-off-the-frame-and-painted-layer-by-layer-over-all-its-tiles.md) (the map, whose tiles are cut at their edges)
- **Sources:** MapLibre GL JS, `src/render/line_atlas.ts` (dashes as rows of a texture, laid out for a whole zoom and scaled between two), at [its main branch](https://github.com/maplibre/maplibre-gl-js) on 2026-12-31;
  the [Shortbread schema](https://shortbread-tiles.org/schema/1.0/) (`oneway`, `oneway_reverse`)

## Context and problem statement

A map draws footpaths and the borders of states dashed, and puts arrows on streets of one way. The lines are meshes that
lie on the GPU, zoomed and restyled without a point sent again, and a tile holds the piece of a street up to its edge.
How are they dashed with none of that lost, and without a break where two tiles meet?

## Decision drivers

- A zoom, another width and another pattern send nothing.
- Lines without a pattern cost what they did.
- A line cut at the edge of a tile shows no seam: neither tile knows the other's piece.
- WebGL2 is a target: no storage buffer in a vertex stage.

## Considered options

1. How far along its line each point is, and how long the line is, lie beside the points; the vertex stage counts how many
   patterns the line holds at this scale, and the fragment stage says where in one it is.
2. Dashes cut into lines of their own as the tile is made.
3. A pattern counted from the start of the line at the length asked for.
4. Rows of a texture, one for each pattern, as MapLibre has them.
5. Arrows placed as glyphs, with the words.

## Decision

Chosen option: 1, because the one number a mesh lacks is a length, and with the length of the whole line beside it a
line can be fitted at both ends.

**§1 The pattern** is a part of the draw: `LineWidth::patterned` makes a `LineStroke` out of a width and a `LinePattern`, which is
dashes or arrows. Its lengths are in widths of the line, so it needs no unit of its own under a width of the canvas, of the
screen or by the scale, and a pattern grows with its line. A line narrower than a pixel counts as a pixel. Dashes of less than two pixels with their gap are drawn as a whole line that
is as much fainter.

**§2 A line holds a whole number of patterns**, as near to the length asked for as that allows, and begins and ends in the
middle of a dash. Two tiles cut a street at one point, so half a dash of each meets there, and a ring closes. A line
shorter than half a pattern is whole, or has no arrow. As the scale changes, the pattern stretches until one more fits.

**§3 The lengths** are measured from the points at the first draw by a pattern (`LineMesh::lengths`), 8 bytes a point, and placed on the
shelf of the points beside them. A mesh drawn whole has none, here or on the GPU. They are bound in two more slots by a
pipeline of its own; the geometry of a segment and the rule that gives a join one owner are one include of both shaders.

**§4 An arrow** is a shape worked out in the fragment stage: as high as its line is wide, twice as long, a head and a thin shaft.
It is measured along the line and away from it, so it bends with a bend. It stands in the middle of its pattern, which
keeps it off crossings and off the edges of tiles. `LinePattern::backwards` turns it against the line.

**§5 The map** has `MapLayer::pattern`. It is no part of what is cut out of a tile, so another one is drawn at once.

### Consequences

- Good, because a frame that changes the scale or the pattern sends the block of its draw alone.
- Good, because arrows cost no placing: a view with a hundred of them does the work of a view with one.
- Bad, because arrows are not in the grid of the words: one that a name lies over is partly under its halo.
- Bad, because pieces of different length have patterns up to half a pattern different in length each, which is seen in short ones.
- Bad, because the lengths of a tile are measured on the thread of the frame that first draws it by a pattern: one pass
  over its points. Whoever makes a mesh for a pattern may call `lengths` before.
- Bad, because the lengths are in `f32`: a line of a million patterns places one to a sixteenth of its length.
- Neutral, because a `Path` keeps its own dashes, with any list of lengths and a phase. A line mesh has one dash and one gap.

### Confirmation

- `crates/flui-engine/src/tests/line_pattern_readback.rs` holds the pixels of dashes along an axis, over cuts, around a ring and
  under another scale, the shape and the way of arrows, and the bytes a change of pattern sends.
- `crates/flui-painting/tests/line_mesh.rs` holds the lengths, what is refused, and that lists with other patterns are other
  lists.
- `crates/flui-map/tests/shapes.rs` holds that another pattern draws the same meshes, and which lines of a style have which.

## Pros and cons of the options

### 1. Lengths beside the points

- Good, because any pattern is a function of two numbers in the shader.
- Bad, because 8 bytes a point are held once more for lines with a pattern.

### 2. Dashes cut with the tile

- Good, because nothing new is drawn.
- Bad, because a dash is as long as the tile makes it: it doubles before the next level comes, and all jump there.
- Bad, because a dash of a footpath is some ten points long, so a path takes many times the segments.

### 3. A pattern counted from the start

- Good, because the length is the one asked for.
- Bad, because the end of a line cuts the pattern anywhere, so each edge of a tile shows a long dash or a long gap.

### 4. Rows of a texture

- Good, because a pattern may have any number of dashes.
- Bad, because the texture is one more resource to keep, and dashes between two zooms are scaled and blended pictures.

### 5. Arrows as glyphs

- Good, because they would keep off the words.
- Bad, because each is placed on the CPU as the view moves, for a sign that has no one place.

## More information

- Revisit §1 where an application needs a list of dashes, and §4 where arrows and names are seen to meet often.
