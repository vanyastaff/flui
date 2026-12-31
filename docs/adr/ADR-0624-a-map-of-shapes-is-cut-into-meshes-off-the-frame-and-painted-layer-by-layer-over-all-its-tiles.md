# ADR-0624: A map of shapes is cut into meshes off the frame and painted layer by layer over all its tiles

- **Status:** Implemented (2026-12-30)
- **Date:** 2026-12-30
- **Related:** [ADR-0613](ADR-0613-a-map-is-drawn-by-flui-over-the-gestures-of-the-viewer-and-its-tiles-are-painted-near-the-camera.md) (the map), [ADR-0621](ADR-0621-lines-made-ahead-lie-on-the-gpu-as-points-and-their-width-is-a-number-of-the-draw.md) (line meshes), [ADR-0623](ADR-0623-an-area-is-cut-into-triangles-where-it-is-made-and-its-outline-smooths-its-edge.md) (area meshes), [ADR-0612](ADR-0612-an-answer-a-server-allows-to-keep-is-kept-on-disk-for-the-requests-that-ask-for-it.md) (kept answers)

## Context and problem statement

A tile that is a picture is soft between two zooms, and its colours are the server's: a dark map is a filter over a light
one. Servers also give the shapes themselves, as Mapbox Vector Tiles. The tile of Paris at level 14 is 613 KB: 50 000
segments of buildings in one feature, 9 000 of streets. How does a map draw them, so that a pan, a zoom and another
theme cost no more than they do over pictures?

In scope: reading the format, a style in Rust, areas and lines. Words are a decision of their own (ADR-0628).
Out: MapLibre's JSON styles, icons, dashes, heights, tiles of one file.

## Decision drivers

- A tile comes from a server: nothing in it may panic, hang or fill the memory.
- The colours are the application's, light and dark.
- Streets meet over the edge of a tile, and an edge of one must not lie over another.
- A browser has one thread.

## Considered options

1. Each layer of the style is one mesh a tile, cut on a worker; the frame lists meshes with colours and widths.
2. Each layer is a `Path` a tile.
3. A tile is drawn once into a texture, for its level and theme.
4. MapLibre Native in a native view.

## Decision

Chosen option: 1, because after a tile is cut everything a map does with it is a number of a draw.

**§1 The source.** `VectorSource::try_new(address, attribution, style)` stands where a `TileSource` does:
`MapView::new` takes either. Its tiles are 512 points wide, as those servers count them, and are shown from
their own size to twice it: shapes are as sharp either way, and the coarser level is a quarter of the tiles. Past the last
level, 14 unless told otherwise, the map goes on for five zooms.

**§2 The style** is a ground and a list of layers, each the areas or the lines of one layer of the tiles, with rules on
properties (`only`, `but_not`), a colour, a width by the zoom and a zoom it begins at. `MapStyle::streets`
draws the Shortbread schema of OpenStreetMap in a `MapPalette`; `MapPalette::of(surface, ink)` makes all its
colours from the two an interface is made of.

**§3 The cut.** What a layer of a style picks, its source, kind and rules, is all the cut depends on, and layers that
pick the same share one mesh: the edge of a street and the street are one. Another colour or width asks for no
tile and makes no mesh. Areas are cut to the tile and a 64th of a point past it, lines at the tile's edge, where the
round ends of both parts make one line. A tile is cut by one job of the background lane. In a browser the same
code runs on the page's thread in turns of 4 ms that all tiles share. It asks every 512 points, because one feature may
hold all houses of a tile. The bytes of a tile are split into features at once, and one area is cut at once,
some 25 ms for the worst that is not refused (ADR-0623 §3); the most tangled of nine real tiles takes 1 ms.

**§4 What a tile may hold.** 8 MiB, 64 layers, 2^16 features, keys and values a layer, 2^18 points a pick, two tiles past its
edge, and 16 MiB of meshes. More is a typed failure of the tile, asked for again later as any other. A feature whose geometry makes no sense
is left out. An area that takes too long to cut (ADR-0623 §3) is cut without its holes, and left out if that takes too long. Of the holes of one area the 500 largest
stay. Outer rings and holes are told apart by the way they go round, and which way is outer by the first ring.

**§5 The painting.** The tiles of one level are painted together: first an opaque square of the ground for each, then
layer by layer over all of them, so all edges of streets lie under all streets. A tile above that stands in for one that
lacks is a level of its own, painted before; it is painted whole, and the squares cover what of it is not to be seen. A
layer one sees through is one group over all tiles. A tile does not fade in: half a street over another is neither.

**§6 The numbers stay small.** The list is counted from a corner of a block of 64 tiles (ADR-0613 §4). Past the last
level a tile is up to 32 times as large, and a block has as many fewer tiles.

### Consequences

- Good, because a pan and a zoom record nothing, and a theme records one list.
- Good, because one source serves every zoom, theme and density of the display.
- Bad, because a tile of a capital takes some 4 MB, half of it on the GPU; a tile of the open country takes 150 KB.
- Neutral, because how many tiles are kept beside those seen goes by what the tiles so far took: 48 MiB is a dozen of a
  capital.
- Neutral, because its words are a picture of their own over it ([ADR-0628](ADR-0628-the-words-of-a-map-are-placed-over-the-whole-view-and-lie-in-a-picture-that-a-pan-moves.md)).
- Neutral, because a server of pictures is drawn as before.

### Confirmation

- `mvt.rs` and `cut.rs` of `flui-map`: a tile with any one byte changed or cut short, the bounds, holes by their
  direction, the edge of a tile, the pauses.
- `crates/flui-map/tests/shapes.rs`: the order over all tiles, the widths at a zoom, another colour without a request
  or a mesh, a group, a tile that is broken, a layer that begins between two levels, the names of Shortbread.

## Pros and cons of the options

### 1. Meshes

- Good, because the engine uploads them once.
- Bad, because the engine needed two kinds of draw.

### 2. Paths

- Good, because nothing is new.
- Bad, because the engine cuts them on the frame's thread, 2 s for the streets of twelve tiles, and again at every
  width.

### 3. Textures

- Good, because a frame is as cheap as over pictures.
- Bad, because it is soft between zooms, which is what shapes are for, and is made again for each theme.

### 4. MapLibre Native

- Good, because it is done, with words and heights.
- Bad, because it lies under the interface, with a renderer of its own per system and none for a browser.
