# ADR-0632: What an application draws on a map is a mesh it holds, and near places are grouped once for every zoom

- **Status:** Implemented (2026-12-31)
- **Date:** 2026-12-31
- **Related:** [ADR-0613](ADR-0613-a-map-is-drawn-by-flui-over-the-gestures-of-the-viewer-and-its-tiles-are-painted-near-the-camera.md) (the map, its camera and its markers),
  [ADR-0621](ADR-0621-lines-made-ahead-lie-on-the-gpu-as-points-and-their-width-is-a-number-of-the-draw.md) and [ADR-0623](ADR-0623-an-area-is-cut-into-triangles-where-it-is-made-and-its-outline-smooths-its-edge.md) (the meshes of lines and of areas),
  [ADR-0628](ADR-0628-the-words-of-a-map-are-placed-over-the-whole-view-and-lie-in-a-picture-that-a-pan-moves.md) (the words, among which the icons are placed)
- **Sources:** [supercluster](https://github.com/mapbox/supercluster) `index.js` (groups from the deepest zoom up) and MapLibre GL JS,
  [GeoJSONSource](https://maplibre.org/maplibre-gl-js/docs/API/classes/GeoJSONSource/), read on 2026-12-31

## Context and problem statement

An application puts a route on a map, a district, the tracks of a year, a hundred thousand shops. A marker is a widget, and a
thousand of them are a thousand elements to build and to lay out for each move. A route of a long journey has a
hundred thousand points, and its colour changes as it is chosen. How does `flui-map` take these, so that a pan costs what it does
without them and a change of colour sends nothing again?

In scope: `flui-map`, for a map of pictures and one of shapes. Out: what is drawn by the height of the ground, a route that is found.

## Decision drivers

- A pan and a zoom send no point to the GPU, and a pan paints nothing.
- The application says what is drawn as it says its widgets: from its state, in `build`.
- What takes long can be made on a worker.
- The words of the streets can be read over a route.

## Considered options

1. The form is a value the application makes once and holds; how it is drawn is said in every `build`. Groups are made once
   for all zooms and shown as widgets.
2. A layer of the style over data in GeoJSON that the map holds by a name, with setters to change it: MapLibre's way.
3. A painter of the application that gets the camera and draws what it likes at each change of it.
4. The groups are found anew at each zoom, from the places in view.

## Decision

Chosen option: 1, because the cost of each part is seen in its type: what is made once is a value to hold, and what is said
in `build` is a few numbers.

**§1 The form.** `MapGeometry` is a mesh of lines, dots or areas in an `Arc`. Its points are `f32`, counted from its first place in a world
of 2^24 units a side, so a point is told to a centimetre near the first and to two metres on the other side of the earth.
Each place is put in the copy of the world nearest to the one before, so a line goes over the 180th meridian the short
way. It has a bounded number of points, and an iterator that does not end, of empty lines too, is refused with a typed error. Clones are the same mesh
on the GPU.

**§2 The drawing.** `MapShape` is a geometry with a fill or a stroke: a colour, a width in points of the screen that goes by the
zoom, a pattern (ADR-0630). `MapView::shapes` takes them in the order they are drawn. They lie over the ground and under
the words, in a picture of their own that the matrix of the tiles moves, so they stand on the streets as these move. They
are painted anew where other shapes are given, where the tiles are counted from another place or level, and where the view comes to
another eighth of the world, on whose copies the drawing depends. A stroke that is seen through is one group: no crossing is darker.

**§3 A tap.** `MapTap::is_on` and `MapTap::nearest_of` find the tap in a geometry, by a distance in points of the screen. A shape has no
callback of its own: which of two that lie over one another is meant is the application's to say.

**§4 The groups.** `MapClusters` groups places once, from zoom 20 to 0, each level out of the one below: what stands nearer than a
given distance becomes one, in the middle of its places by their weight. A level is a list from north to south, so those in
view are found without a walk over all. Places that are as near at zoom 20 stay one group, or a house with fifty
shops would be a pile that no zoom parts. `MapView::clusters` builds a widget for each group in view and half a view
around it, and builds others only where the map comes to another level or past those. The widget of a group keeps its state in
groups made anew where the group stands in the same place for as many.

**§5 The icons.** `MapLayer::icon` stands an icon over a place of the tiles, and the name goes under it where there is
room. They are words to the placing of ADR-0628: an icon is a glyph of a font, takes its room by its own size and comes before its
name, so where only the icon fits it stands alone. `MapStyle::streets_and_places` asks the application for the icon of each kind of
`MapPlace`, so no font is in a binary that does not name one; `MapPlace::material_icon` answers from Material's under the feature `material-icons`.

### Consequences

- Good, because a route of a hundred thousand points is sent once, whatever its colour and the zoom.
- Good, because a group is a widget: it takes a tap, has a name in the accessibility tree and moves as any other.
- Bad, because a shape says nothing to a screen reader: the application names what matters beside the map.
- Bad, because one place more is a geometry or a grouping made anew.
- Bad, because places on both sides of the 180th meridian are in two groups.
- Neutral, because a tap looks at each segment of the geometry it is asked about.

### Confirmation

- `crates/flui-map/tests/over.rs`: the places and widths over zooms, a pan that paints nothing, one group for a stroke seen through, the way
  over the 180th meridian and its copies, another colour on the same mesh, taps, what is refused.
- `crates/flui-map/tests/clusters.rs`: groups that part, a short pan that builds nothing, one address, ten thousand places that are
  all there at each zoom.
- `crates/flui-map/tests/words.rs`: an icon over its place and its name under it.
- Measured in a container: a hundred thousand places are grouped in 0.16 s in one town and in 0.54 s over a part of the earth, and are dots
  in 11 ms.

## Pros and cons of the options

### 1. A value that is held

- Good, because what is dropped by the state is gone from the GPU too, and no name is looked up at run time.
- Bad, because a form made in `build` is sent anew each time: the documentation says to hold it.

### 2. A named source with setters

- Good, because a style in JSON can speak of it.
- Bad, because the map has a second state beside the application's, and a wrong name is found at run time.

### 3. A painter with the camera

- Good, because anything can be drawn.
- Bad, because each move of the camera records all of it again and sends its points.

### 4. Groups by the view

- Good, because nothing is made before.
- Bad, because a pan changes which places are looked at, and so the groups that stay in view: they jump under a finger.
