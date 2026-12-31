# ADR-0628: The words of a map are placed over the whole view, and lie in a picture that a pan moves

- **Status:** Implemented (2026-12-31)
- **Date:** 2026-12-31
- **Related:** [ADR-0624](ADR-0624-a-map-of-shapes-is-cut-into-meshes-off-the-frame-and-painted-layer-by-layer-over-all-its-tiles.md) (the map of shapes, its style and its tiles),
  [ADR-0626](ADR-0626-a-word-goes-along-a-line-and-under-a-halo-as-the-paragraph-it-is.md) (a word along a line, and its halo),
  [ADR-0613](ADR-0613-a-map-is-drawn-by-flui-over-the-gestures-of-the-viewer-and-its-tiles-are-painted-near-the-camera.md) (the map and its camera)
- **Sources:** MapLibre GL JS, `src/symbol/placement.ts` (a state of opacity a symbol) and `src/symbol/cross_tile_symbol_index.ts` (one symbol over levels, by its text and anchor), at [its main branch](https://github.com/maplibre/maplibre-gl-js) on 2026-12-31;
  the [Shortbread schema](https://shortbread-tiles.org/schema/1.0/)

## Context and problem statement

A tile of the centre of Paris names 2700 pieces of streets, and a view has room for a hundred words. Which hundred, and
where, depends on all that is seen: a name may cross the edge of a tile, two tiles name one street, and a turn or a zoom
makes other names meet. The words stand upright and keep their size while the ground under them turns and grows. How does
`flui-map` choose and place them, so that none lies over another, none jumps, and a finger on the map costs no more than
it does without them?

In scope: names of places and streets in the tiles of a `VectorSource`. Out: words of the application's own.

## Decision drivers

- A pan records nothing, as over a map without words.
- A word that is there stays where it is while there is room for it, over the levels of tiles too.
- A browser has one thread, and a word needs the fonts of the application.
- What a server sends is bounded before it is worked on.

## Considered options

1. The names are cut out of a tile with its shapes, and placed over the whole view a few times a second, on the frame's
   thread; they are a picture of their own over the ground.
2. The same with the shaping and the placing on a worker.
3. Each tile is placed for itself as it is cut, with its words in its own picture.
4. All words that could ever be seen lie on the GPU, with a number each for how much it is seen, and only those numbers are
   placed anew: MapLibre's way.

## Decision

Chosen option: 1, because after the names are cut the work of a whole view is about a millisecond, which needs neither a
worker nor buffers that are kept in step.

**§1 The names.** A layer of a `MapStyle` made by `MapLayer::words` picks names out of a tile as other layers pick areas and
lines, in the same job (ADR-0624 §3): the text under `name`, or under `name_<language>` where `MapStyle::language` asks
for one, a number that says which goes first, and a point or a line. The pieces a street is cut into are joined where
they meet, the straightest way on where more than two do. A tile gives a layer 8192 names at most, each of 160 bytes, and
65 536 points of streets. Of a view 8192 places for words and 131 072 points are looked at, those of the upper layers first.

**§2 The placing.** All names in the view and 128 points around it are put in order: the upper layer of the style first, then
the greater number, then a word that is there already. Each takes its room in a grid of 32 points if that is free, and is
left out if not. A place has its name over it. A street offers its middle, the middles of its halves and so on, and where
its name stands now: these are places on the street, so they are the same after a zoom, in the next level of tiles and
on the other side of a pan. A street that turns by more than 40 degrees at a corner under the word, or by more than 75 in
all, is no place for it. The name of a street stands again 320 points further on at the nearest, whichever tiles say it. Two
places of one name are two, unless tiles of two levels say so within 48 points.

**§3 The picture.** The words lie in a picture in points of the view, over that of the ground. A pan moves its matrix.
A zoom and a turn paint it anew with the same words: a place's name upright, a street's turned with its street. They are
placed anew at most every 200 ms, where a tile came, the map was turned or zoomed, or a pan came near the end of what was placed. A
word comes in and goes in 150 ms, and at once for who asked for less motion.

**§4 The shaping.** A word is shaped when it is placed for the first time, at most 24 a frame, and the words that are there
stay until all of the next are known. Sizes go in half points, so a zoom shapes a word again now and then. A paint the
map did not ask for comes from other fonts or another setting of the text: the next one has all of them shaped again. Another
colour is painted with the words that are there.

**§5 The style.** The size goes by the zoom and one under 6 points writes nothing, so a city lets go of its name where the
view is inside it. `MapLayer::as_large_as` names only what is large on the screen by its own area: tiles name each cistern.

**§6 Who has it read, and who needs large text.** The names that stand are regions of the picture (ADR-0223), at most 64, those in the view first and of them those
that were placed first, a street once: an assistive technology says one as a finger comes over it, and goes from one to the next. A place's icon and its name
are one region, and an icon whose name had no room says it all the same. The words are as large as the person set text to be, up to
twice what the style says: past that a view has room for a few. Which words are written goes by the style alone, so large text brings no name that was too
small. Of a system that answers each size of text by itself, as Android does, one answer is taken, that for the size of the words of the source, and all words of the map
grow as that one. Without an answer for that size, which any text laid out in it brings, they are as the style says.

### Consequences

- Good, because names cross tiles, and no word is cut or said twice at a seam.
- Good, because a map at rest and one that is dragged ask for no paint of the words.
- Good, because the words are text as any other: every script, fallback face and variable font.
- Bad, because the words lag behind a quick zoom by up to 200 ms: they overlap for that long as streets come nearer.
- Bad, because a street that crosses the edge of a tile is two lines, so a short one there may have room for its name on
  neither.
- Good, because the names are in the accessibility tree at their places, in the order of their importance.
- Bad, because large text leaves room for fewer names.

### Confirmation

- `crates/flui-map/tests/words.rs`: the places of names, which have room, a map that is turned and turned over, a pan of many
  words, a tile that comes late, another colour, the way round the world, the
  next level, fading, a language, the size by the zoom and by the person, the names that are said.
- `names.rs` and `cut.rs` of `flui-map`: the pieces of a street, the bounds, the edge of a tile.
- Measured in a container without a GPU on real tiles of Paris in a view of 900 by 640 points, `flui-map` optimised: 171 names
  that may stand, 95 words placed in 1.0 ms; a frame that shapes 24 of them takes up to 1.9 ms.

## Pros and cons of the options

### 1. Placed on the frame's thread

- Good, because words, camera and tiles are of the same moment.
- Bad, because a display of 4K has some five times the names, and as much more work five times a second.

### 2. On a worker

- Good, because the frame does nothing.
- Bad, because the fonts of the application belong to the thread of its interface, and a browser has no other.

### 3. Tile by tile

- Good, because a tile is placed once.
- Bad, because a name over the edge of a tile is cut or left out, and a turned map has its words turned.

### 4. All words on the GPU

- Good, because a placing changes one number a word.
- Bad, because words that are never seen are shaped and kept, a fourth kind of draw is needed, and MapLibre keeps an index to know a
  word of one level in the next.
