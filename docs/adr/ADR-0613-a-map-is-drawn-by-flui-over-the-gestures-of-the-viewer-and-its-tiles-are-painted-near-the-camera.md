# ADR-0613: A map is drawn by FLUI over the gestures of the viewer, and its tiles are painted near the camera

- **Status:** Accepted (2026-12-30)
- **Date:** 2026-12-30
- **Related:** [ADR-0612](ADR-0612-an-answer-a-server-allows-to-keep-is-kept-on-disk-for-the-requests-that-ask-for-it.md) (kept answers), [ADR-0166](ADR-0166-combined-viewer-gestures.md) and [ADR-0209](ADR-0209-nested-scroll-connection.md) (the viewer's gestures), [ADR-0425](ADR-0425-content-snaps-to-the-device-grid-in-its-rest-frame-and-a-transform-states-whether-it-is-moving.md) (a transform states whether it moves), [ADR-0431](ADR-0431-image-loads-wait-for-their-slots-by-viewport-level-and-ktx2-decodes-as-an-encoded-image.md) (loads by level), [ADR-0088](ADR-0088-official-packages-sdk-and-facade.md) (official packages), [ADR-0498](ADR-0498-an-http-request-means-the-same-on-every-host.md) (what a request says)

## Context and problem statement

A map is the third thing ADR-0577 was made for. There is no system view for it on Linux, Windows retired its own, and MapKit, Google's and Mapbox's
views each bring their own looks, gestures, terms and, two of them, a key and a price per load. A map in a native view also lies under the interface:
no widget is fixed to a place of it without lagging a frame.

In scope: raster tiles from an address, the camera, gestures, widgets at places, the words a source asks to show. Out, a line of `docs/gaps.md` each:
vector tiles, lines and areas, clusters, terrain, routes, a position from the device, maps to take offline.

## Targets

| Target | Bar |
|---|---|
| A pan over tiles that are there | no build, no layout and no list recorded; the tile layer's transform is patched |
| A zoom or a turn over tiles that are there | no build and no layout; the engine draws the kept list under another matrix |
| A fling | the tiles of the place it ends at are the first the server hears of after the release |
| A hole | none while an ancestor of the tile is in memory |
| A seam between two opaque tiles | no pixel of the background at 64 zooms by 16 turns, by readback |
| A marker against its place on the picture, zoom 22 | half a device pixel at most, still and moving |
| Which tiles a 4K window shows, in which order | under 50 µs, no allocation once grown |
| The application's own pictures | none sent away; at most two decodes of tiles beside theirs |

## Considered options

1. Draw it ourselves: one render object paints the tiles, over the gestures `InteractiveViewer` has.
2. The same with a widget for a tile, as `flutter_map` does.
3. MapLibre Native in a native view.
4. Each system's own view.

## Decision

Option 1.

### §1. What an application writes

```rust
// in `create_state`
let map = Map::new(MapCamera::at(GeoPoint::try_new(55.7522, 37.6156)?, Zoom::new(12.0)));
// in `build`
MapView::new(&map, TileSource::try_new("https://tiles.example.org/{z}/{x}/{y}{r}.png", Attribution::new("© Example").link(terms))?)
    .markers(shops.iter().map(|shop| MapMarker::new(shop.id, shop.place, ShopPin(shop)).anchor(Alignment::BOTTOM_CENTER)))

map.go_to(MapCamera::at(place, Zoom::new(15.0)));       // moves there, the shorter way round
map.show(bounds, EdgeInsets::all(24.0));                // as near as all of it is seen
map.camera().get(ctx);                                    // MapCamera, where the last move came to rest
map.live_camera().get(ctx);                               // at each frame of a move
MapView::on_tap(|ctx, tap| found.set(ctx, tap.place));    // a GeoPoint
```

`GeoPoint` is a latitude and a longitude in degrees, finite, the latitude within ±90, the longitude brought into ±180. The projection is the web's Mercator, which ends at ±85.0511°; a place past it is drawn at
the edge. `GeoBounds` is a south-west and a north-east corner; one whose west is greater than its east goes across the 180th meridian.

**`Map` holds a camera: the centre, the zoom and the bearing.** It is the application's, as a `Video` is. What a view shows follows from the camera and from the view's own size: two views of one map have one centre, a view that changes its size keeps it, and a camera or a
`show` set before the first layout holds from the first frame. A matrix would name the top left corner of one view.

What a view can not show is held back in the view and not written into the camera: the zoom to what the source has and to where the world fills the view's height, and the centre to where the view does not look past a pole.

### §2. The gestures are the viewer's, taken apart from its matrix

`InteractiveViewer` has every way to pan, zoom and turn: a finger, two, a trackpad, a wheel, the keys, assistive actions, inertia, the rubber band, the nested scroll. The machine that does it is bound to a `Matrix4` over the child's box. It becomes generic over **the place** that is looked at and **the rules** of a place:
the rules are pure functions, and the machine alone owns what goes on in time.

```rust
trait SceneRules: Clone + PartialEq + 'static {
    /// What is looked at: the viewer's matrix, a map's camera.
    type Place: Copy + PartialEq + 'static;

    /// Where `step` leads from `from`, as far as the bounds let, and what of it was taken.
    fn after(&self, from: Self::Place, step: SceneStep, view: Size<f64>) -> Option<Taken<Self::Place>>;
    /// `place` pulled past its bounds by `stretch`: what the rubber band shows.
    fn stretched(&self, place: Self::Place, stretch: SceneStretch) -> Option<Self::Place>;
    /// What a double tap does here.
    fn double_tap(&self, place: Self::Place) -> DoubleTap;
    /// How large the scene is shown, its bounds and its step, and the words for a size.
    fn reading(&self, place: Self::Place) -> SceneReading;
    fn words(&self, value: f64) -> String;
}
```

- **A step** is in points of the view, so no bound and no tolerance is in the units of a scene that is 2^22 times larger. It says what it is, a pan, a pinch, a wheel's, a notch nearer or further, a value to come to, since each is refused in its own way: a pan is taken in part and by axis, a pinch whole or not at all, a wheel's is held to the bounds. The functions change nothing, so the machine asks before it claims a wheel's notch from a scrollable above.
- **`SceneController<P>`** holds the place, tells who listens, and holds the run: a fling, a snap back, a `go_to`. `TransformationController` is the one of a matrix. A place written from outside stands: it ends the stretch, the snap back and a `go_to`. A fling goes on from it, since an application that holds the scene to bounds of its own writes at each step of one. A press ends a fling and a `go_to`; a snap back ends when the press turns out to be more than a tap.
- **The motion is the controller's**, counted over the views that hold it: with two views of one map both know that it moves.
- **Where a fling ends** is told as `rests_at`: the place after the way friction has left (`FrictionSimulation` gets the closed form of its end). What a scrollable above takes of it is known only step by step, so it is a forecast, made again when the run changes.
- A gesture steps from what the view shows, which the map's rules hold to its bounds first, and writes that. New rules end a run, as another size of the view does.
- **The handlers are wired once** for a configuration. A move builds nothing: what is drawn follows the controller as an `Animation` of the place, `RenderAnimatedMatrix` for the viewer, and the node of assistive technology alone is built again where the reading changed.

The map's rules differ from the viewer's in words of their own: at the greatest zoom a double tap does nothing (the viewer goes back to its least); a notch, a double tap, `+` and `-` end at a whole zoom, where a raster tile is sharp, and a pinch ends where it ends. The sideways axis has no end and takes everything; the other ends at the poles.
The viewer behaves as it did, and its tests are not touched, but for two things that were wrong: a value written from outside while a stretch shows ends the stretch for good, and assistive technology that sets a value then lands on it.

### §3. The tiles

**Which level.** `round(zoom)`, held to what the source has. Where the address has `{r}`, a display of more than one pixel a point asks for `@2x`. Never for a level deeper, which would be four times the requests and labels half as high.

**Which tiles.** The view's four corners go into tile space, and the convex shape they make is walked row by row: a turned map asks for what it shows and no more.

**In which order.** The map keeps the list of what it lacks and has six under way at once, the places a server of HTTP/1.1 gives one client. Whenever one ends, the most wanted of the rest goes, judged by where the camera is at that moment: first what is seen at the place the move
comes to rest at, by its distance to the middle; then what is seen now; then, at rest, the one or two tiles two levels up that cover the view, a stand-in for whatever comes next, and a ring of one tile around. What is in none of these is dropped, and its request with it. A queue ordered as it was filled would serve the places a fling has long left.

**What stands in.** Under the tiles, from the coarsest up, lie the ancestors in memory of those that lack, each drawn once, the one part of it that the view shows; then the tiles of the level; over a gap, those of the four below that are here. So a gap shows the place, only softer. A source that says it is see-through has no stand-ins:
it would show twice. A tile that comes later than 100 ms after it was asked for fades in for 150 ms; one from memory or the disk is there at once.

**A failure** leaves the stand-in. "404", "204" and an empty body mean that there is no tile, which is remembered for the last 4096 places. "429" and "503" stop the source for 30 s, then 60 s, up to 5 min; `Retry-After` is not read, since the cache of images tells a status and no headers. After any other the tile is asked for again when 5 s have passed,
then 10 s, up to 5 min.

**Who loads and keeps them.** An `ImageCache` of the map's own, on the interface's lanes, with the host's client and `Keep::OldFirst` (ADR-0612): one map must not send the application's pictures away or hold their places. This is an exception to ADR-0387, which wants one cache for what the
interface shows. It holds three times the tiles the view shows, 48 MiB at most on a phone and in a browser and 192 MiB elsewhere, and memory pressure empties what is not seen. It decodes two at once, on the interface's lane: that is what a map may take from the application's pictures.

### §4. How they are painted

One render object paints all of them. It paints in the points of the level, counted from a tile near the camera, under one transform layer of its own. A tile's corners are whole numbers under 2^16; the layer's matrix has a move of the view's size. So a kept recording stays valid under any pan (the engine admits moves
under 2^23), and `f32` is exact. The list is recorded anew when the set or a stand-in changes; the count's origin moves with it.

**No seam.** At rest and unturned the map itself rounds the layer's move to the device's pixels, the engine fits each edge to a pixel, and neighbours that meet still meet. While the zoom changes or the map is turned nothing is fitted. The engine draws an image as a corner and two edges in `f32`, so the far side of one tile and the near side of the next are an ulp apart, and a pixel's middle between them would show the background. Then, and only then, each opaque tile reaches 1/64 of a point over its right and lower neighbours, which are drawn after it, with antialiasing off:
no pixel is left out, and none is mixed, since the one on top is opaque. Two see-through tiles are mixed in at most one in 15 of the pixels along a turned edge. The strip is over ten times what the roundings come to in a view of 4096 pixels. The list is recorded once as a zoom begins and once as it ends.

On a display of one or two pixels a point and at a whole zoom a pixel of a tile is a pixel of the screen; at 1.25, 1.5 or 3 it is resampled.

### §5. Markers

`MapMarker::new(key, place, child)` holds any widget, laid out once at its own size, unscaled and unturned by the camera. The key says which one it is, so that a removed shop does not hand its state to the next.

A render object of many children places them at paint: the place from the same rounded move the tile layer has, and then rounded once. A marker is a repaint boundary, so a move of the camera patches the moves of the layers that are seen and records nothing.

- Of the copies of the world a marker is in the one nearest to the middle. An element has one place, one hit box and one node.
- A press on a marker is the marker's at once: the machine hands out the double tap as a mount of its own, the map puts it on the tiles, and the layer of markers over them answers a hit on a marker alone. A press that stops a moving map is no tap, as in a list. A drag that starts on a marker moves the map.
- A marker that is not seen is neither painted nor hit. It stays in the tree of assistive technology as a node that is off the screen, as a row in a list is, and to focus it moves the map there.

A marker is a widget with a layer. A thousand is what this is for; more points need a layer that draws, which comes with lines and areas.

### §6. What a source is owed

`TileSource::try_new` takes an `Attribution`, and there is no other way to make one: every public source asks for its words on the map. `MapView` shows them in a corner over the tiles, as text that is read and links that are pressed;
`.attribution_elsewhere()` leaves them to the application.

No source is built in. The server of OpenStreetMap is named in the documents with its terms and is nobody's default: it is run by volunteers and
[asks](https://operations.osmfoundation.org/policies/tiles/) for the exact address, a `User-Agent` that names the application, the cache headers kept and nothing loaded for later use.

So a native client says who asks: `User-Agent` with the application's name, on a request that has none of its own. The name has no version: a server that answers `Vary: User-Agent` would make each release start with an empty folder (ADR-0612 §2). In a browser the page's own stays: naming another is a header the
server has to permit first, and tile servers do not.

### §7. For assistive technology

A map is a region with a name, "zoom 12" as its value and the viewer's actions; the markers and the attribution are in it. Its node is made anew as the zoom comes to rest, not at each frame. A picture of streets says nothing to one who does not see it: the documents say that a map without markers or a list beside it is not accessible.

### §8. Where it lives

An official package, `flui-map`, over `flui-sdk` alone, behind the facade's `map`: an application without a map builds none of it. `flui-sdk` has to give, behind a feature `images`: `ImageCache`, `ImageCacheConfig`, `ImageSource`, `LoadServices`, `ImageLoadErrorKind`, and of `http` `Http`, `HttpCapability`, `HttpUrl`, `Keep`. §2 is in `flui-widgets`, the `User-Agent` in `flui-native`.

It is built in three changes: the gestures apart from the matrix (§2, but for what a map alone needs: a `go_to`, `rests_at`, and the run held by the controller); the map with tiles and their source (§1, §3, §4, §6); markers (§5, §7).

### Consequences

- Good, because a map is the same on six systems, tested without a window and without a network, and a widget on it never lags.
- Good, because it has the application's looks: a dark map is a colour filter on one layer.
- Bad, because a raster tile's labels turn with the map and are soft between two zooms; vector tiles answer that (the next record).
- Bad, because a public server is somebody's: an application with users needs a source it has a contract with.
- Bad, because a map from MapKit costs an Apple application nothing and brings places and routes that this one does not.

### Confirmation
To be named with the code: a row for each target.

## Pros and cons of the other options

### 2. A widget for a tile
- Good, because nothing new is needed.
- Bad, because a pan builds and lays out the ring at each step, and each tile's box snaps by itself: the seams `flutter_map` has had since its start.

### 3. MapLibre Native
- Good, because vector maps are done, with 3D and terrain.
- Bad, because it is C++ with a renderer of its own per system, none for a browser from the same code, and lies under the interface as a native view.

### 4. Each system's view
- Good, because it is the map users know, with places and routes.
- Bad, because Windows and Linux have none, Android's needs a key and Google's services, and markers of ours lag it by a frame.
