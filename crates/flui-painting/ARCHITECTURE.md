# flui-painting Architecture

`flui-painting` is two things under one name: the recorder that turns a
render object's (or a `CustomPaint` painter's) drawing into a
[`DisplayList`](src/display_list.rs), and the text stack that shapes an
inline span on Parley, answers layout queries on the result and hands the
engine a rasterizer for its glyphs. Nothing is rasterised here — `flui-engine`
replays the list.

The paint, style and text values (`paint`, `styling`, `typography`, plus
`Alignment`, `BoxFit` and `TextBaseline`) are owned here too (ADR-0098 §8), and
geometry comes from `flui_foundation::geometry`.
Design decisions are recorded under [Mapping decisions](#mapping-decisions).

---

## Module map

| Concern | Files | What lives there |
|---|---|---|
| Recorder | `canvas.rs`, `canvas/{state,transform,clipping,drawing,scoped,bounded,recording,measuring}.rs` | `Canvas`: the `dart:ui` surface, save/restore, transforms, clips, `draw_*`, and the `with_*` helpers that pair a save with its restore; `RecordingCanvas`: a canvas lent to a painter, which answers what it drew and whether that moves with where it was started; `MeasuringCanvas`: one that answers how far it draws |
| Wire vocabulary | `display_list/{mod,area_mesh,command,command_ops,line_mesh,paragraph}.rs` | `DisplayList` (interned transforms, ops, payloads and cached bounds), `DrawCommand` (the transform and op the reader yields, which resolves the op's payload ids), `DrawCommandBuf` (an owned command with its payloads), `DrawOp` (the closed enum `flui-engine` matches exhaustively), `DrawCommand::bounds`, `ShapedParagraph` (the shaped text `DrawOp::Paragraph` and `DrawOp::ParagraphShadow` carry, decision 18), `LineMesh` (polylines made once, on any thread, drawn in a `LineWidth` and a colour each draw gives, decision 28), `AreaMesh` (areas cut into triangles as they are added to it, decision 29), `BlurSigma` (a text or box shadow's bounded blur), `BoxShadowSide` (outside a box or inside it) |
| Text | `text_layout/{host,fallback_chain,fallback_tables,registered_faces,font_resolve,drawn_faces}.rs`, `text_painter/{mod,laid_out,measure,paint,baseline}.rs`, `text_painter/long_text.rs` | `TextPainter` and `LaidOutText`, its borrow-checked committed-layout witness; `LongTextPainter`, a long text of one style in blocks; the boxes of either's placeholders (`text_painter/placeholders.rs`); `HostFonts` (the one host font scan a collection is fed from), the per-platform fallback lists and the order a fed collection falls back in, family resolution |
| App font collection | `text_layout/collection.rs` | `FontCollection` (the app's shared, add-only fontique collection), `HostFontFeed` (the host's faces, added off the owner thread; which of them join is `collection/host_faces.rs`), `HostFaceCache` (what the feed delivered, for a restart's fresh collection) and `FallbackOrder` (what the host and the tables put in its fallback lists); constructed by the composition root |
| Per-UI runtime text context | `text_layout/context.rs` | `TextContext`, one UI runtime's Parley font and layout contexts over the `FontCollection`, used through `&mut`; constructed by the runtime, one context per UI runtime; every `TextPainter` measurement shapes on it |
| Parley shaping | `parley_text/{shape,inline_box,breaks,breaks/hyphenation,shape_cache,shape_cache/{charge,kept_paragraph,kept_text,sightings},line_ends,stable_widths,cut,caret}.rs`, `parley_text/shape/{balance,box_rects,cutting,display,kept_line,label,line_boxes,prepared,shown,widths}.rs` | `TextContext::shape`: a `ParagraphSpec` (styled spans, the boxes among them, width, line height, direction, `max_lines`, overflow, height) to a `ParagraphLayout` which takes other widths by adding its lines up (ADR-0491) and hides what an ellipsis stands for (ADR-0503), whose `metrics()` read the lines it has, whose `to_shaped()` is the paragraph paint records, and whose caret, hit-test, selection, line and word queries `TextPainter` answers from (decision 15) |
| Text boundaries | `text_boundaries.rs`, `text_boundaries/{dictionaries,words}.rs` | Grapheme and word boundaries over ICU4X, the segmenters Parley clusters with: what hit-testing snaps to and word selection picks from, and what `flui-widgets`' editor steps through (ADR-0416 §6); each query segments from the start of its line. The words of a script without spaces come from the dictionaries of two features, and Parley is given those that say where a line may end (ADR-0627). One tailoring: a U+FFFC, the character of a placeholder, is a grapheme and a word of its own (ADR-0452 §9). Parley has a box as one, and a shaping split on each side makes a U+FFFC with no box one too. `line_break_between` says whether a line may break beside one, by UAX #14, which a paragraph with boxes answers Parley's breaker with |
| Raster side | `glyphs/{mod,key,registry,rasterizer,outline_span,color_glyph,colr,svg,bitmap,msdf,drawn,host_glyphs}.rs`, `glyphs/svg/{document,convert,raster}.rs`, `glyphs/msdf/{union,texels,cells,held}.rs` | `GlyphKey` (a face named by font blob, plus MSDF mode), `FontRegistry` (faces and interned variation instances, and which glyphs draw in colour), `FontRasterizer` (unified `skrifa` scaler for outlines, `COLRv0`/`COLRv1`, `SVG ` glyphs through a bounded subset interpreter (ADR-0476), bitmap strikes, and 3-channel MSDF; `color_image`, where a key's colour image lies without drawing it), `ColorImage`, `GlyphRasterizer`, `PlacedGlyph`, `GlyphImage` |
| Paint values | `paint/{style,path,shader,effects,effect_parameter,device_kernel,blur,blur_kernel,local_reach,image,ktx2,clipping,blend_mode,canvas}.rs`, `paint/path/` | `Paint`, `Path` (with shape hint, `PathOp` boolean ops, `DashPattern`, `PathMeasure`, `hit_test`, and SVG path data read and written), shaders (gradients of a `ColorRamp`, plus Naga AST-validated WGSL `FragmentProgram`s), filters (`Blur` with `TileMode`, `Dilate`, `Erode`, `Matrix`, `ColorLut` 1D and 3D LUTs; their numbers are `FilterLength`, `FilterAmount` and `UnitAmount`, which hold no NaN and no infinity, and `ImageFilter::device_sigma` and `device_radius` map their lengths to the device for the engine and the scene alike, ADR-0447), images (pixels in `ImagePixels::Rgba8`, or `Rgba16Float` for one wider than sRGB, or a `Ktx2Image` of `BC1`/`BC3`/`BC7`/`ETC2`/`ASTC`/`RGBA8` blocks with mipmaps, read through `Image::content`, parsed by `Image::decode` and decoded on the CPU only by the reader that needs pixels, `BC7`, `ETC2` and `ASTC` only with `ktx2-software-decode`, ADR-0431, ADR-0474), clip and blend modes: the vocabulary the recorder records. `BlendMode::coverage_class` is the one classification coverage, compositing and damage route on; it and every blend predicate derived from it, `ColorFilter::modifies_transparent_black` and `Color::blend` name every mode with no wildcard arm |
| Scene 3D | `scene3d.rs`, `scene3d/{bent,bent_rays,camera,mesh,morph,bvh,glb,glb/{files,reference,json,buffers,coordinates,draco,materials,meshes,meshopt,meshopt/{attributes,filters,indices},nodes,skins,targets,lights,animations,writer},model,model/{animation,light,part,pose},light,placement,radiance,environment_map,scene,second_uvs,shown,skin,mesh_joints,texture_wrap,vertex_color}.rs` | `Camera3d` (`Perspective` and `Orthographic` projections, `screen_to_ray`), `Mesh3d` (`Vertex3d`, `quad`/`cube`/`uv_sphere`, Khronos glTF 2.0 loader, with the lights of `KHR_lights_punctual`, and `.glb` encoder), `ModelFile3d` (a `.gltf` or `.glb` that says which files beside it it needs and is given them, ADR-0614), `Model3d` (the nodes and animations of a file, and the `Scene3d` of each moment of an `Animation3d`, ADR-0588), `ModelPose3d` (how a model stands at a moment, which mixes with another of the same model, ADR-0601), `SkinPose3d` and `MeshJoints` (a mesh that bends at its joints, up to sixteen of them for a vertex, and where a pose puts its vertices and its box, ADR-0592), `MorphTarget3d` and `MorphWeights3d` (the other shapes of a mesh, and how much of each an instance shows, ADR-0600), `MeshBvh` (binned SAH BVH and watertight `f64` Möller-Trumbore raycasting), `TextureWrap` (what a texture shows past its sides, ADR-0609), `SurfaceContent` (`Image` and depth-bounded `SurfacePicture`, ADR-0414), `Scene3d` (where it shows an instance and the surface on it, and how large, `placement.rs` and `shown.rs`; `PbrMaterial`, directional lights, at most `MAX_PUNCTUAL_LIGHTS` point and spot lights as `PunctualLight3d`, and an `EnvironmentLight3d` of `RadianceSh9` spherical-harmonic radiance, projected from an equirectangular image on the CPU, ADR-0435, and the `EnvironmentMap` its surfaces reflect, filtered from one, ADR-0569), and `CardScene3d` (`Card3d` with `4x4` `Matrix4`, shared depth testing, and `WBOIT`), recorded via `Canvas::draw_scene3d` and `Canvas::draw_card_scene3d` (`DrawOp::Spatial`) |
| Painted values | `paint_value.rs` | `PaintValue<T>`: a value a render object paints, `Fixed` by its view or `Live`, a `LiveValue` that reads one field of its owner's `PaintSource` (a `PaintRecord` in a `flui_foundation::Hosted`) at paint; the field is a `RecordField<I>` of the record's tuple, read by this crate's sealed `PaintField`, so no application code runs at paint (`paint_field_is_sealed`); values that read one source share its subscription, which the render object holds while attached (ADR-0423 §3) |
| Style values | `styling/*.rs`, `lerp_impls.rs` | `Color` (straight-alpha, extended-range sRGB encoding, `display_p3` for a wide colour; `lerp` in premultiplied Oklab), `LinearRgba` (unclamped linear RGBA / Display P3), borders, radii, decorations, `ColorRamp` (decision 13) and the gradients that hold one, shadows |
| Text values | `typography/*.rs` | `TextStyle`, spans, alignment, decoration (`TextDecoration`, `DecorationThickness`), metrics |
| Layout-facing values | `alignment.rs`, `box_fit.rs`, `typography/text_baseline.rs` | `Alignment` and its directional form, `BoxFit`/`BoxShape`/`FittedSizes` at the root; `TextBaseline` in `typography` |
| Decorations | `styling/box_decoration_paint.rs`, `styling/{broken_border,box_shadow_paint,table_border_paint}.rs` | `BoxDecoration::paint` / `BoxDecoration::hit_test`, `TableBorder::paint`: a decoration value records itself |
| Decorations that follow the text | `styling/{sides,logical}.rs` | `BoxDecoration<T, Logical>`, `DecorationGeometry`, gradients and images with an `AlignmentDirectional`: `resolve` with a direction makes the physical one a painter takes (ADR-0579) |
| Test support | `testing.rs`, `testing/colr_font.rs`, `testing/bitmap_font.rs`, `testing/svg_font.rs`, `testing/stroke_font.rs`, `testing/font_file.rs` | `record`, the collection and host-scan queries tests read, `EVERY_BLEND_MODE`, a list a compile-time match keeps complete, and generated fonts that draw a colour glyph on any host: `colrv1_gradient_font` (a `COLRv1` gradient), `colrv1_foreground_font` (a `COLRv1` glyph painting the foreground), `colrv1_large_font` (a `COLRv1` glyph wider than the compositor draws at 256 px), `colrv1_variable_font` (a `COLRv1` glyph whose paint varies with `wght`), `sbix_strike_font` (an `sbix` bitmap strike), `sbix_strikes_font` (several, each with its origin offset), `svg_glyph_font` (an `SVG ` table of `SvgDocument`s, plain, gzip, stored as given or a prefix of the document before, with an optional `CPAL` palette), `svg_glyph_font_over_strike` (an `SVG ` glyph over an `sbix` strike), `svg_glyph_font_over_colr` (an `SVG ` glyph under `colrv1_large_font`'s paint), `svg_paths_font` (a glyph of many paths, for timing) and `gzip_member`, written by the `font_file.rs` table writer (`testing` feature) |
| Pixel comparison | `pixels.rs`, `pixels/{diff,likeness,golden,run}.rs` | `compare_rgba8`, the metric of two RGBA8 frames of one adapter, `Likeness`, that of two adapters' (ADR-0598), and `GoldenStore`, a directory of reference PNGs beside the `goldens.toml` that names the adapter they were drawn on and its tolerance, which compares, blesses and writes the actual, expected and diff images (`pixels` feature, ADR-0400 §6) |

---

## The recorder

Every `draw_*` on a canvas that keeps its drawing records one op through
`Canvas::record` under the absolute
transform at recording time. The list interns that transform (ADR-0306 §1):
it stores each op with a list-private id of its entry in the list's transform
table, the identity takes no entry, and an op under the same CTM as the last
entry reuses it, so the ops of one run share one `Matrix4`. `append` rebases
the appended ids by the receiver's table length. The reader
(`DisplayList::iter`, `get`, `&DisplayList: IntoIterator`) yields
`DrawCommand { transform: &Matrix4, op: &DrawOp }`; commands under one entry
yield the same reference. Clips are the one thing that scopes — `DrawOp::Save`/`Restore`
are unit markers the engine uses to unwind its clip stack. A `Clip::None`
clip records nothing. A `DisplayList` has no `&mut` surface: nothing outside
the crate can add, remove, or edit a command, so its cached `bounds()` is
always the union the recorder computed (`op.local_bounds()` through the
command's transform), and `Option<Rect>` because a list of only clips or
`Paint`s has no extent (which is not an empty rect at the origin).
`DisplayList::append_isolated` splices a recorded run that clips, saves or opens a layer inside a
save/restore scope: the run inherits the caller's clip, and its own root clips end with it. A run
that only draws changes no replay state and is appended as it stands (`DrawOp::scopes_replay`).
An empty run records nothing. The engine's
`inline_picture_replay_owns_its_root_clips` pins this through readback.

`DisplayList::damage_extent` is how far a list can change pixels: the ink of each draw, cut by the
clips open where it was recorded. The canvas carries a box around what they leave open
(`display_list/clip_box.rs`, saved and restored with the transform); an `Intersect` clip and a
layer's bounds narrow it to their own box, a `Difference` clip leaves it, since a box cannot say
what a hole takes, and a refused clip empties it. A draw that lies in the box keeps its extent, one
that leaves it is cut, and one without a bound (a colour fill) takes the box. Two shapes that do
not touch can still share a pixel, whose size only the transforms outside the list tell, so ink
beside its clip counts as a strip of the clip along the nearest edge
(`a_pixel_shared_by_ink_and_clip_is_in_the_extent`). A blurred draw is not cut: it keeps its extent
where its shape lies in the box and the blur reaches less than the box has, and takes the box
otherwise, since a shear outside the list may bring the blur of what is cut off into the clip.
A drawing its painter bounded (`Canvas::draw_within`) counts as the rect it stated, cut as a draw is.
`bounds()`, the box layout reads, is not cut.

A `MeasuringCanvas` lends its painter a `Canvas` (`start_at`) and answers only what it learned of the
recording (`take`), for the paint walk's measure of a subtree a clip hides
([ADR-0490](../../docs/adr/ADR-0490-a-paint-draws-the-subtrees-its-clips-show-and-measures-the-ones-they-hide.md) §4).
On it a draw whose extent is known before what it draws is built goes through
`Canvas::draw_or_measure` and records the extent, the bounds and no op: a paragraph and its shadow,
whose glyph lists are what a hidden row would cost. The canvas counts it, so `Canvas::len`, `is_empty`
and `bounds` answer as in a drawing, and only the list lacks it. A shadow may turn out to draw nothing
(`Canvas::draw_or_measure_in_doubt`), so after one neither the count nor the bounds are a drawing's. A
painter that asks for them then, reads the list, or ends the measure (`take_recording`, `reset`,
another canvas in its place) has `RecordingMeasure::drawn_blind` answer no, and `CanvasRecording::drawn_blind` too
where it drew: only a drawing tells how far its ink reaches.

`Canvas::draw_within` runs a drawing whose painter states its bound. The bound is what the drawing adds
to `damage_extent` on every canvas, so a measure takes it and runs nothing; the count and the bounds are
in doubt after it. The drawing is a scope: what it leaves of transforms, clips and saves ends with it. A
build with debug assertions panics where a command of a closed list (`DrawCommand::surely_inks`) inked
outside the bound, and where the drawing started the canvas anew, which a measure cannot know of.
`TextPainter::ink_bounds` and `BoxDecoration::ink_bounds` state the bound of what they
paint, where it can be told without painting.

A recording that holds a caller's value
(`DisplayList::holds_callers_value`) is handed back in `RecordingMeasure::held`, to be dropped where the caller's
code may run.

Non-finite input is refused at record, by the op's kind
([ADR-0306](../../docs/adr/ADR-0306-display-list-commands-hold-local-geometry-under-interned-transforms.md)
§4): `DrawOp::is_finite` checks every value an op holds, its path's points
(through a flag `Path`'s edits keep current) and its paint's values (checked
once, when the canvas interns the paint). A refused draw is left out, a clip
becomes an intersection with an empty rectangle, a save-layer opens
unbounded (replacing a non-finite paint with a default fill that preserves its
colour, blend mode, and anti-alias flag, while keeping an already-finite paint
unchanged), and a scope marker under a non-finite
transform is kept under the
identity, so every scope stays balanced and the list's extents stay finite.
An op under a finite transform with a perspective row
(`Matrix4::has_perspective_row`) is refused the same way
([ADR-0465](../../docs/adr/ADR-0465-a-canvas-op-recorded-under-a-perspective-row-is-refused-at-recording-and-perspective-is-drawn-by-a-transform-layer.md)
§2), except that its save-layer composites a transparent `SrcOver` paint, so
no command of a list holds a perspective row; a `Transform3d` layer draws under
a camera. The canvas keeps one `transform_refusal` beside its matrix, read from each
product, since a later factor can clear a perspective row.
`DisplayList::refused` counts the refusals by reason, `append` sums them and
`Canvas::finish` warns once when one is not zero. The canvas has no
finiteness `debug_assert!`, so a release build and the dev profile do the
same thing; a finite value too large for the engine's `f32` payload stays the
engine's refusal.

`Canvas::reset` takes the recorded ops and the paint pool out and resets
every field before it drops them: an op's destructor can run user code (a
paragraph's font bytes are a caller's `Arc<dyn AsRef<[u8]>>`), and one that
panics leaves an empty canvas (ADR-0306 §7).

The wire carries no serde ([ADR-0066](../../docs/adr/ADR-0066-display-list-command-representation.md)).

A canvas holds each paint it draws with once (`PaintPool`, `src/canvas/paint_pool.rs`):
draws with equal paints share an allocation, within a recording and from one recording to
the next. The four paints met last are compared first, the others are told apart by a hash
kept beside each, and once there are more than 64, those of earlier recordings among them, they are
looked up in a
SipHash-seeded `HashMap`. The recordings after `take_recording` share its paints until the
canvas has met 64 and begins again; a paint with a shader, which may hold a caller's
image, always goes with its recording. `Path` is
copy-on-write over `Arc<kurbo::BezPath>`
(`src/paint/path.rs`): a path the list keeps for a `DrawOp` (`ClipPath`, `Path`,
`Shadow`) holds that `Arc` plus an inline shape hint (`Rect`, `Oval`, `RRect`, or
`RSuperellipse`), a pending
offset, a fill type and a finiteness flag, and recording a caller's path
copies no geometry. A constructor and a translate fit the hint's corners to its box
(`ShapeHint::fitted`): radii longer than a side are scaled, a corner zero or negative on one axis
is square, and four square corners make a rectangle, so every reader takes the corners the path
is drawn with. A rounded rectangle of any corners, a rounded superellipse whose corners are
circular with radii up to half its shorter side (the shapes
`flui-engine`'s direct instanced SDF fill accepts), and an empty path, leave
records the offset instead of moving curves: the hint moved by the offset is the shape,
its bounds are that box widened by the curve tolerance, and the GPU's analytic
fill, shadow and clip routes read it, so a Material or Cupertino surface's shape is recorded,
moved, filled, shadowed and clipped to without building curves. The
first read builds the hint's curves where the
constructor would have and then moves them by the offset, the same steps an eager path
takes, so when a path is read never changes its elements, its equality or what
`Path::lerp` accepts; how serde keeps the hint is stated with `Path` deserialization below.
A clone
taken before that read builds its own curves. Any other rounded superellipse, a shape
with a coordinate beyond 1e9 (so the bounds' 1e-3 widening stays far above any
rounding), a rectangle and an oval
are built at once: they are drawn from their curves, so their clones share one build.
`PathCommand` is the element `Path::commands` yields,
not the storage.
A stored command is its `DrawOp` and one word for its transform id. The
payloads larger than the rest (a path, a rounded rectangle, a rounded
superellipse, `DRRect`'s two rounded rectangles, an image region's placement,
an image nine-slice placement, a texture placement, a vertex mesh, a sprite
atlas, a border's band and a colour filter) live in the list's payload buffer, which `clear`
empties and keeps, and the op holds a `PayloadId<T>` that
`DrawCommand::payload` resolves; a payload equal to the last one stored, known
without building it, is stored once (ADR-0333). `const` assertions in
`src/display_list.rs` hold `DrawOp` at most 64 bytes and a stored command
at most 72; `display_list_record` (criterion) measures the recording cost.

A payload stands in its entry behind `RecordedPayload` (`src/display_list/recorded.rs`), which marks the
payload's kind when one is recorded and asks for the mark when one is read ([ADR-0594](../../docs/adr/ADR-0594-a-binary-holds-the-drawing-of-a-payload-only-where-the-program-records-one.md)).
A program that records no scene, mesh gradient, vertex mesh or atlas carries none of the code that
draws one, under whole-program optimisation. A new match over the kinds reads each payload by
`RecordedPayload::read`; a host that reads lists another image recorded calls
`DisplayList::accept_from_other_images` first.

A run is recorded into the buffers of the runs before it and kept in a list of its own.
`DisplayList::refill` moves the commands out of a recording: where the kept list has no room for
them it takes a buffer of exactly their number, so a scene grows by what its runs draw and the
recording keeps the buffers it grew. Handing a long run over with its buffers would save the move,
and have the scene keep the slack of a buffer grown by doubling, or of a longer run recorded there
before, and the next recording grow one again. `take_room` gives an empty list each buffer of
another empty one that has more room than its own.

`Canvas::finish` is infallible: an unbalanced save fires a `debug_assert`
and a `tracing::warn!`, then the list ships as recorded, which is what
`PictureRecorder.endRecording()` does in release. `restore()` on an empty
stack is a silent no-op for the same reason.

`Canvas::skew` takes shear factors, mapping `(x, y)` to
`(x + sx * y, y + sy * x)` before the existing canvas transform. The public
`shear_factors_map_the_named_axes_in_recorded_commands` test in `tests/recording.rs`
checks mapped coordinates and the recorded damage extent.

---

## Text

`TextPainter` is the facade `RenderParagraph` drives. Render-object measurements
use a `TextMeasurement` combining borrowed shaping scratch with explicit numeric
sizing authority and the boxes of the text's measured placeholders. Standalone `layout`, intrinsics, `dry_size` and `dry_baseline`
also accept `&mut TextContext`, using fixed sizing unless the painter has an
override (decision 14). `layout` shapes the paragraph once on Parley
(`TextContext::shape`: a `ParagraphSpec` with prepared numeric span sizes,
width, height, `max_lines`, wrapping and overflow) and reads size and baselines from the
`ParagraphLayout`'s `metrics()`, which are read off the lines once a breaking.
The `ShapedParagraph` it paints is collected from the same layout by the first
painting (`ParagraphLayout::painted`), so a paragraph that is measured and never
drawn collects no glyph. Intrinsic widths come from the same shaping
(`content_widths`, decision 9).
What a query shapes of a text that is not laid out yet, or is laid out as a label that does not answer,
stays with the painter as its probe
(`src/text_painter/probe.rs`): the next query and the layout move its lines (ADR-0491) or
break them again, so a text asked for its widths, its height and its baseline and then laid
out is shaped once. Any other text that is laid out answers a query for another box from a
copy of its layout that shares the shaping. A changed text or setting leaves of either its buffers alone, for the next
text to be shaped in (`NextShaping`).
Merged/scaled span styles and the root default are prepared once per uncached
measurement. A committed layout reuses that owned typography for its intrinsic
widths; height and dry probes use the same preparation path.
The prepared value stays private and measurement-local, and does not replace
the authored span tree or freeze the font collection.

A placeholder is one U+FFFC of the text and one inline box of its layout (`parley_text/inline_box.rs`,
ADR-0452). Its span states the box's size, or the measurement gives it, one for each measured placeholder in
ordinal order; another count is `TextLayoutError::PlaceholderCount`. Where the boxes stand is part of
what the text is shaped from, and how large they are only ends and places the lines: a layout asked for with
boxes of other sizes takes the shaping, sets them (`Shaping::take_boxes`) and is broken again. An intrinsic
width may be asked with other boxes than the layout has: the committed layout answers one asked with its own, and
the probe any other. A line is as tall as the boxes it shows (`shape/line_boxes.rs`), and
`TextPainter::placeholder_rects` reads them where the shown lines have them (`shape/box_rects.rs`): `None` for
one a line limit cuts or an ellipsis hides. The ideographic baseline stays at the foot of the first line's
text where a box hangs below it (`LineBoxes::under_text`). A text with a box is never a label.

The painter's cache keys on the context's collection and its
`FontCollection::generation`, so a layout from another UI runtime's collection, or
from before a registration, shapes again. Equal width constraints, including
`+INFINITY` for an unbounded maximum, reuse that cache; nearby finite widths
retain the existing epsilon comparison. Equality is checked before subtraction
because subtracting equal infinities produces NaN. The app's collection is fed
from one scan of the host's fonts (`HostFonts`): its faces, the generics the bundled
faces leave unbound, and FLUI's fallback lists for the host (decision 17); a
style's family is resolved by one rule (decision 8).

Beneath the painters' caches the context keeps laid-out paragraphs
(`parley_text/shape_cache.rs`), as Skia's `ParagraphCache` does beneath
Flutter's. A text is found by what shapes it: its characters, the sizes, fonts and
spacing of its spans, the direction. A later layout of it in the same box, or of
left-aligned text in any box its lines fit as they stand, shares the shaping (the
layout, its text and span records) through an `Arc`, with no shaping, no line
breaking and no copy. In a box that ends the lines elsewhere, or under another
alignment, line limit, wrapping or ellipsis, its lines are found anew from that
shaping and nothing is shaped, but for a text the cache has as a label alone, whose lines are shaped once
and kept beside it (ADR-0533). A fill is in no shaping: the painter holds the
fills of its spans' glyphs beside it (`GlyphFills`). The first painting of a kept
shaping is kept with it and the fills it is in, so a later painter in those paints
that `ShapedParagraph` instead of collecting its glyphs again, and one in others
builds its own. One whose gradients take more than those the text was shaped with is
not kept, since nothing counts them. The cache keeps a text the second time it is shaped, and a further
layout of a kept text the second time it is asked for. Until then it is remembered by its hash
alone (`shape_cache/sightings.rs`: about 65 536 hashes of four bytes, in sets of a cache line that each
forget their oldest), so a counter, the rows of a scrolled list or a text dragged through a hundred
widths hold no paragraph for the cache.

What a painter holds is not counted against the cache, since letting it go would give nothing
back: a kept paragraph is the allocations its painters hold, and each hold is counted as it is
taken and given back (`shape_cache/charge.rs`). A painter holds the paragraph for as long as it shares
the shaping, its lines moved to another width or not, and lets go of it with a copy of its own. A
shaping is counted apart from what each paragraph has beside it: a text cut to several boxes and
kept in each shares one, which is counted once and is in use while a painter holds any of them. The
bound is on what no painter holds, an estimate of 32 MiB of buffers and paintings. It holds when the
context is trimmed (`TextContext::trim`), which a pipeline does once a frame's layout has settled,
after a layout that failed, and when it goes, after its render objects. Until then what no painter
holds may come to what the cache held in all at the last trim, where that is more: a page taken away
has given its texts back before the page shown takes its own. Where a second window holds its own
page meanwhile, that is as much again until the next trim.

The layouts of one text stand together, 16 at most, and the text is found while any of them is kept: a page
shown at another width takes its texts from the ones on screen, whichever box they were first laid out in.

Past the bound a hand goes round the texts, as a CLOCK's does, and takes the layouts no painter holds
that nothing has found since it last had them to take. So a page has the whole bound while another
is shown, where a table that counted both would drop each page for the other. Two pages larger than
the bound shown in turn each come back with the bound's worth of their texts: the ones that came back
before outstay the ones shaped anew. Three share it. There are at most 65 536 paragraphs, their texts
found by hash; past that many on screen a further text is shaped by each painter of it.

A registration (the collection's generation) and `reclaim` drop them all.
`tests/shape_cache.rs` holds what a text is found by, the admission, the shared painting,
that a kept text lays out what one shaped for its box does, what leaves and what stays, and both
resets; `a_page_taken_away_leaves_the_context_its_bound_of_texts` (`flui-rendering`) the trim.

A line broken at a soft hyphen (U+00AD) ends with the hyphen of the face it is in there, U+2010 or else `-`
(`parley_text/shape/hyphen.rs`). Parley takes the break and draws nothing, so the hyphen is drawn for the
glyph without advance the character has, in its run, size and fill, and nothing is shaped for it. The line is
as wide as with it, for the break, the alignment, the caret and the least intrinsic width alike: a break
whose hyphen leaves the box is not taken. Parley does not say where a line it has just broken ends, so
`ClusterEnds` tells it from the line's width and asks the broken layout once at the end; an end told wrong
is corrected and the lines are broken again. A text with such a line is broken at each new width, since no range of
widths is known to keep its lines. Under `Hyphens::Hidden` the line ends there with nothing drawn or counted,
and the shape cache keeps the text apart from the same one with its hyphens.

Where a line may end beside the places of UAX #14 is a list found once at the shaping (`parley_text/breaks.rs`,
[ADR-0631](../../docs/adr/ADR-0631-a-word-is-parted-by-the-patterns-of-its-language-and-korean-breaks-between-words-where-a-text-asks.md)):
inside a word, with a hyphen, under `Hyphens::Auto`, and not inside a word of Korean under `WordBreak::KeepHangul`.
The text is not changed. Parley is told by `set_line_break_override`, whose function gets two characters and no
place, so `BreakHints` counts the pairs it is called for; `LineEnds` and `ClusterEnds` read the same list. The hyphen of a
parted word has no glyph of the text to stand for, so it is drawn past the last one.

A text in one style, left to right, a glyph a cluster or for a ligature's letters, is kept as a `Label`
(`parley_text/shape/label.rs`, ADR-0533): the run's face and metrics, and a glyph and an advance a letter. A
painter's layout makes it of the layout Parley built for a text on one line, a measurement never does, and
`KeptLine` is what painting and the queries read of either. It answers for each box the line fits. "Delivered" takes
432 bytes beside its painter. `a_label_answers_as_its_lines_do` holds the two forms equal to the bit.

The third text in a style on a context, and each after it, is not Parley's (`parley_text/shape/prepared.rs`,
[ADR-0637](../../docs/adr/ADR-0637-a-label-in-a-style-set-before-has-its-letters-shaped-alone.md),
[ADR-0638](../../docs/adr/ADR-0638-a-paragraph-in-a-style-set-before-ends-its-own-lines.md)). `PreparedStyles`
keeps the face, the line's box and what Parley gives `harfrust` for the style, and the text goes to `harfrust`
whole, in place of a builder, an analysis and a breaking: a fifth of the time of a label and under half of that of
a paragraph. `harfrust` marks the places where a line edge would change a letter, so its lines are
counted from sums at once (`LineEnds::of_steps`), at every width the text is moved to, and `LabelRow` is one of them.
What the style does not tell (a character another face may draw, two scripts, a line that ends inside a word or
where that changes a letter) goes to Parley, whose label has its text shaped again by the first box that ends its
line. A space a line edge sets another width, as before a `T`, is shaped with its neighbours as at that edge, and the label
keeps the width (`EdgeSpace`).
A style whose second text does not come out the same to the bit is left to Parley whole. A font registered or a
`reclaim` lets go of the styles.

Any other shaping holds the heap it fills. Parley builds a layout in buffers that grow by doubling, and
reserves a glyph for every character though a cluster holds its own where it has one, at its
pen. So a text new to its painter is built in the one layout the context keeps for that
(`TextContext::working_layout`) and keeps a copy whose buffers fit it (`Shaping::fit`). The same text in another size or font is
built there too, and so is one more than twice as long as the longest its painter's buffers have
held, or less than half, or of so many more or fewer spans; a text of many short lines is as long as
what those take. A text near those, as a counter's next
value and a field's next key are, is built in its painter's own buffers (`Shaping::serves`), and
keeps the room they had. Other lines of the same text grow in the buffers they are in too, by more
than the lines where one ends inside a word, whose parts Parley shapes again beside the whole. A
paragraph the cache comes to share gives all such room up.
`tests/text_memory.rs` holds what a text keeps, what a new and a changed one ask of the heap, and
that the cache counts what it holds.

A paragraph laid out at another width keeps its shaping, unless that was a label Parley set. Its lines are added up (ADR-0491): Parley breaks them
at the first width that moves them, the
second reads from the shaping where a line may end and by how much each cluster moves the pen
(`parley_text/line_ends.rs`), and each width after that is an addition a cluster and a comparison a word,
which give the number of lines, their height, the widest one and the range of
widths that has the same ones. Nothing is placed for it. What reads where the lines
stand (a painting, a caret, a hit test, the line metrics) goes through
`ParagraphLayout::parley_lines`, which has Parley break a layout into the lines that were
counted; a paragraph read at its last width is placed at once at the next, in a layout
of its own, and one that is counted and then read holds a second layout until a width moves its lines. The
size is the same to the bit whichever way it was found: a line is added up as Parley's breaker adds it, in
`f32` from its own start, and a paragraph is as wide as the sum of its widest line.

Sums do not tell the lines of a text where a word is cut, a line ends inside one and the clusters at that edge
change (a hyphen the face kerns; ideographs seldom do, and Parley is asked once which edges are so), a
letter is spaced back by more than its own width, the runs differ in height, a box stands in the text
or the face gives a word another width at the edge of a line.
Parley breaks it then, and the breaking that moves the lines also finds how far the
width can go on the same way before they move again (`parley_text/stable_widths.rs`):
each breaking in Parley starts a reshaper of its own, which reads the face again at the
first edge the font kerns across. Text with a letter spaced back over the ones before
it, or wider than its box, has no such range while a line of it wraps, since the length
of its line does not tell where the line ends. Whether a letter is spaced back is walked
once a shaping, and at each breaking where a span sets its letters or words closer than
the font does, since a line edge shapes the letters beside it on their own.

Balanced lines (`TextWrap::Balance`, ADR-0581) are the lines of a narrower box: `parley_text/shape/balance.rs`
finds its width, where the paragraph is laid out with Parley's breaker (`balanced_width`) and where it is moved
to another box with sums (`ParagraphLayout::count_lines`). `StableWidths` speaks of the box, not of the width
the lines are broken at, which `CountedLines::width` holds. It reaches down to the balanced width for lines that are
counted alone: they are all as high, where others may be balanced in one box and too high in the next.

An indent (`TextIndent`, ADR-0584) takes its room from the lines it names: a line ends where it is wider than
the box less its indent, in Parley and in the sums alike. The box a line needs is `box_for`
(`parley_text/indent.rs`), the least one for which that difference holds, since the sum of the two rounds
otherwise. A label has no indent, so the shaping keeps it beside the layout and a text of one line pays nothing.

Where an ellipsis may stand for some of the text (`TextOverflow`, ADR-0503), the paragraph also holds a
`Cutting` (`parley_text/shape/cutting.rs`): the ellipsis, shaped once for a style and shared by the
cache, and for each kept line the range of its text that is hidden. `parley_text/cut.rs` finds a range
from the advances of the clusters, the same for a line that is counted and for one Parley broke, so a
width shapes nothing and the size, the range and the painting agree. The kept lines are as many as
`max_lines` allows and as end within the height of the box. A line is set whole and what is hidden is
taken out of it as it is read (`parley_text/shape/shown.rs`): the painting, the carets, the boxes and the
line metrics walk the same pieces, a cluster or the ellipsis, and the ellipsis is one cluster that spans
its range. `TextPainter::overflows` tells whether any of it leaves a box of a size, which is what a
render object asks before it clips.

At a width that moves no line, left-aligned text of a left-to-right paragraph keeps its
lines, their heights and baselines, its intrinsic widths and its `ShapedParagraph`, the
same `Arc`: only the width of its box changes, and the painting is as wide as its lines
and not as the box. `TextPainter::layout` answers such a width from its cache before it
prepares a span, and asks the heap for nothing under a fixed or linear text sizing;
under an exact one the sizes the answer stands on are pinned in the attempt that asks
(decision 14).
`tests/text_rewrap.rs` holds how often Parley is asked in each case, that a paragraph
nothing reads allocates nothing at a new width, that a left-aligned one keeps its
painting, and that every one lays out at every width what a fresh one does.

`LongTextPainter` (`text_painter/long_text.rs` and its folder) is the painter of
a text of one style that may be long and is edited, a field of many lines. It cuts
the text into blocks of whole paragraphs, each a `ParagraphLayout` of its own; an
edit lays out the blocks it touches, and a viewport paints the blocks it shows
([ADR-0492](../../docs/adr/ADR-0492-a-long-text-is-laid-out-in-blocks-and-an-edit-lays-out-the-blocks-it-touches.md)).
Every query answers what a `TextPainter` over the same text answers, but for the glyphs of
characters without a script that begin a paragraph (ADR-0492 §1), which
the `long_text` suite holds over generated texts and chains of edits, with the count
of shapings an edit makes and the order of what the blocks paint. The blocks stay
out of the shape cache, where a long text would push out what labels share.

`TextPainter::paint` records `DrawOp::Paragraph { paragraph, offset, fill }`
with the very `Arc<ShapedParagraph>` its cache holds (ADR-0065, ADR-0416 §4):
the engine rasterises those runs and shapes nothing. The root's fill, a colour or a
gradient, rides on the command; a span's own is carried by its runs. The layout names
no fill: the painter keeps each span's beside it, so a new fill of the root keeps the
very `Arc` (unless it takes the colour of a span, or leaves one behind), a span's builds
a new paragraph from the measured layout, and none shapes or breaks a line
(ADR-0065). A gradient is laid over the box of the text it was set for
(`parley_text/shape/text_box.rs`), and crosses the display list as a `PlacedGradient`,
which can be drawn there: one that cannot is the flat colour of its fill
([ADR-0509](../../docs/adr/ADR-0509-a-text-is-filled-with-a-colour-or-a-gradient-and-the-glyph-pipeline-draws-both.md)).
`describe_spans` prints the fill a
span paints with. A `TextStyle` holds inline what most styles set and keeps the rest (`RareFields`)
behind one shared pointer; its fields are private, so where a property is kept is its own
affair. `TextStyle::layout_affecting_eq` and
`TextSpan::layout_affecting_eq` destructure every field with no `..`, so a new
field is classified as shaping or not before it compiles;
`every_style_and_span_field_is_classified_by_what_the_shaped_paragraph_holds` checks
each classification against the shaped paragraph. A `ShapedParagraph` names no
shaper: its text, size, line count and ink bounds, a face table of
`FontBlob`s (the font bytes and the blob id keys name them by), and runs of
glyph ids and logical positions with each run's face, size, variation
coordinates, synthesis and fill (decision 18). Truncation keeps the lines
the metrics keep; an ellipsis is a run of its own, in the style of the root
(ADR-0503 §4).

A span's background and shadows paint around that op (ADR-0309).
`TextPainter::paint` records a filled rectangle per line box of each span with
a background (the ellipsis under the root's), then, for each
distinct shadow list in span order, one `DrawOp::ParagraphShadow` per shadow,
then the paragraph. A shadow's paragraph is built from the measured layout
without shaping (`ParagraphLayout::silhouette`): the glyphs whose cluster starts
in a casting span, attributed by byte offset since spans that differ only in
paint share a run, with every run's fill cleared. `SpanPaint::of` destructures
every paint field of a style with no `..`, the twin of `layout_affecting_eq`. A
blur is a `BlurSigma`, finite, non-negative and at most 128 logical pixels; a
shadow with a non-finite radius or offset, or a transparent colour, records
nothing. A paint-only `set_text` replaces the backgrounds and shadows with the
layout kept. `tests/text_paint_attributes.rs` pins each rule.

A span's decoration is drawn from its font (ADR-0310). `TextStyle::decoration`
is paint only: `None` inherits, `TextDecoration::NONE` clears, and the lines,
style, colour and `DecorationThickness` scale are read in `SpanPaint::of`.
`ParagraphLayout::decorated_stretches` walks the kept lines' visual clusters,
attributed by byte offset, and merges adjacent clusters with one resolved value
into a stretch that ends at the line's last visible glyph (trailing spaces and
the break are not decorated, the ellipsis takes the root's). A stretch takes
the decoration metrics of its largest run, `DecorationMetrics::of`, which
trusts a font's offsets within an em of the baseline and a thickness up to a
quarter em, and otherwise falls back to an eighteenth of an em: Parley fills
in HarfBuzz's pixel defaults for a font without the metrics, so the guard
holds only against a font that reports values out of that range. Underlines and overlines
record before the paragraph, line-throughs after, as rectangles or paths of the
existing vocabulary (`text_painter/decoration.rs`); a pattern of more than 4096
steps, or finer than its coordinates can place, draws solid.
Underlines and overlines are recorded in runs that leave the glyphs crossing them free
(ADR-0552): `RuledStretch::along` asks `ParagraphLayout::ink_within` (`parley_text/shape/line_ink.rs`) for
the ink in the band of each line, which `glyphs::OutlineSpans` reads off the outlines, and
`SpanDecor` keeps the runs with the layout.
A canvas that only measures is told a box that holds the backgrounds and the decorations of a paragraph whose lines
are counted and stand in no layout (`ParagraphLayout::room_beside_glyphs`), so a page of links out of view is
resized without placing a line.
`TextPainter::paint_with_decorations` draws a decoration over byte ranges the
same way, and `LongTextPainter::paint` over the blocks in view: `RenderEditable`'s composing
underline uses one or the other.
`tests/text_decorations.rs` and `tests/skip_ink.rs` pin each rule.

Carets, selection boxes, word boundaries, line metrics and hit-testing read
the same `ParagraphLayout`, which the cache keeps beside the paragraph
(`parley_text/caret.rs`, decision 15): a query never shapes. `HostFonts` lays
nothing out: it is one fontdb scan of the host with the generic families and
fallback lists picked for it, a value the app's shared engine services build
and drop once `FontCollection::with_host_fonts` has fed the collection from it
(decision 17). No font state is process-global. A registration loads the
collection (decision 11). The embedded faces (`fonts.rs`) are in every collection: with
`bundled-fonts` the text face, which binds its generics (decision 16), and each icon face with
its own feature, which the package that draws with the family turns on (ADR-0397).

The raster side is `glyphs` (ADR-0416 §5). What crosses to the engine is the
`ShapedParagraph`; the engine's atlas registers each run's face in its
`FontRegistry` (`FontRegistry::prepare_run`, which also interns the run's
variation coordinates) and places the run's glyphs with
`ShapedRun::placed_glyphs(key, whole, offset, scale)`: `PlacedGlyph { key:
GlyphKey, x, y }` in device pixels, the paragraph's top-left being
`whole + offset`. `whole` is whole pixels, which only move the glyphs;
`offset` is split in `f64` into whole pixels and a fraction narrowed to `f32`.
The pen, that fraction plus `x × scale`, is floored into a whole column and
binned to a quarter pixel with one rule for every sign, and the row is
`round(baseline × scale)` plus the floored vertical offset, each plus both
whole parts. A glyph's column, row and bin thus depend on the bits of `offset`
alone: a caller that moves the paragraph by changing `whole` and keeping
`offset` places every glyph as many pixels away with the same key, on either
side of 0 and at any magnitude (`placed_glyphs_move_with_whole_pixels`). The
engine passes a translation's whole pixels as `whole` for that reason; folding
them into `offset` rounds the fraction at the translation's magnitude. A glyph
whose pen alone is outside the `i32` range is omitted
(`placed_glyphs_omit_a_pen_the_split_would_saturate`). For a non-negative
position these are the rules cosmic-text placed glyphs with; cosmic-text
truncated, which placed a glyph differently on each side of 0.
`ShapedRun::grid_placement` returns the `GridPlacement` that rule computes once per run, and
`GridPlacement::place` places one glyph by it: the engine places a colour glyph of a field-route
run on the device grid that way, after `FontRegistry::is_color_glyph` names it as drawn in
colour from its `COLR` paint, its `SVG ` glyph or colour bitmap (ADR-0471 §2, ADR-0476 §1,
`the_face_names_its_color_glyphs`), and culls it by `FontRasterizer::color_image`: the box the
raster of a key lies in, read through the code the raster runs (the same strike, paint,
variation location, synthetic skew and subpixel offset) without compositing it, or
`ColorImage::Oversized` where the `COLR` paint or `SVG ` glyph is wider than the compositor
draws and the raster is the outline (`a_color_image_lies_where_its_raster_lies`).
The atlas draws through the `GlyphRasterizer` trait: a key type
plus `rasterize(&mut self, key)`, deterministic per key, with `None` for a key
the rasterizer cannot draw (the atlas does not place it and asks again next
use). `FontRasterizer` implements it with `GlyphKey`: blob id and face index,
glyph id, the size rounded to `GlyphKey::SIZE_STEP` (a quarter pixel, so a font size
animated through layout rasterizes once per step, not once per frame,
`a_font_size_animation_rasterizes_one_glyph_per_size_step` in flui-engine), an interned
variation instance, a colour-glyph foreground (the text's colour made opaque, set by
`FontRegistry::color_glyph_foreground` on every route and only for a glyph whose `COLR` paint
reads `CPAL` index `0xFFFF` or whose `SVG ` glyph paints `currentColor`, either form being the
one drawn at some size; a shadow keys none, `a_colr_foreground_glyph_paints_in_its_runs_colour` and
`a_colour_animation_rasterizes_again_only_a_glyph_whose_paint_reads_the_foreground` in
flui-engine), a horizontal
quarter-pixel bin, hinting, MSDF mode and synthesis. A `VariationId` carries the random
identity of the `FontRegistry` that minted it, so a rasterizer over another
registry refuses it instead of drawing its own instance at the same index. It
drives `skrifa` 0.49 outlines, `COLRv0`/`COLRv1` paint graphs, `SVG ` glyphs and embedded
bitmap strikes, in that order of preference for colour (a strike drawn smaller than its size
averaged over the area each pixel covers, `a_strike_drawn_smaller_averages_the_texels_each_pixel_covers`, and one drawn larger
interpolated, `a_strike_drawn_larger_interpolates_between_its_texels`), with `zeno`'s
analytic scanline coverage. An `SVG ` glyph is read by `glyphs::svg`, a bounded subset
interpreter (ADR-0476): its document's stored and inflated bytes, the `<` and `=` the parser
reserves for, its nodes, the walk's visits and depth, operations, segments, clip shapes,
references and nesting are each bounded before the work they bound, a glyph that uses more is
refused and draws its outline, and its raster's passes shrink the side its image may have. The
registry caches each conversion or refusal per face and glyph within 512 entries and 8 MiB,
keeping it before it counts or logs a refusal, so a refusal is read and counted once
(`svg_glyphs_drawn_as_fallback`), and each document per face, offset and length. The converted
operations keep `currentColor` and `CPAL` variables symbolic until the raster resolves them
from the key. Outlines match the recorded
bitmaps `tests/parley_oracle.rs` checks bit for bit on
Parley-shaped Latin, Cyrillic and Greek (Roboto) and icon glyphs (Material
Icons), against bitmaps recorded from cosmic-text before it was removed
(`tests/common/raster_recorded.rs`), on vendored faces only so the result
does not depend on the host. Complex scripts
and colour emoji have no vendored face and are not compared there. The key has
no vertical bin because the placement floors a glyph's row before binning,
so its vertical bin is always zero. A registry holds every blob a key names,
so a key stays valid after fontique's source cache drops the file
(`a_held_blob_keeps_its_keys_across_a_prune`, `src/text_layout/context.rs`).

`GlyphImage` owns one validated, immutable bitmap (ADR-0122). Its constructor
checks `width * height * bytes_per_texel` in the target's `usize`; an
unrepresentable size or incomplete buffer cannot cross the rasterizer boundary.
Either zero dimension requires zero bytes before any dimension conversion or
multiplication. Immutable getters expose placement, format and `&[u8]`, with
no dimension setter, mutable buffer or serialization constructor bypass.
`FontRasterizer` admits its scaler output through the same constructor and
returns `None` when that output cannot form an image. Deterministic output per
key remains a rasterizer obligation: validation proves a complete bitmap, not
that a later rasterization has the same dimensions or texels.

The public `tests/parley_oracle.rs` scenarios cover mask/RGBA glyph-image admission,
short and excess buffers,
format/length disagreement, empty-axis extremes, overflow and a healthy next
image. `compile_fail::trybuild_ui` pins E0451 for literal construction, E0616
for dimension mutation and E0594 for pixel mutation through the getter, with a
passing constructor-and-getter caller. The bitmap oracle continues to
pin actual producer output.

---

## Thread safety

`#![forbid(unsafe_code)]`. Display-list values and shaped paragraphs cross the
raster boundary as immutable `Send + Sync` data. Sizing policies, answer leases,
preparation debt and their `TextPainter` remain owner-local. `Canvas` and
`TextPainter` are mutated through `&mut self` by one owner.
The text path takes no lock: the crate's `clippy.toml` disallows `Mutex` and
`RwLock`, and its two `#[expect]`ed sites are off that path: the registered faces
(`text_layout/registered_faces.rs`) and the host face cache
(`text_layout/collection/host_face_cache.rs`), each a `CrossThreadMutex` (ADR-0418). It declares no process-global font
state.

The Parley path takes no FLUI lock. A `TextContext` is `Send` and used
through `&mut` by the UI runtime that owns it (flui-rendering lends it to one
measurement at a time), so two UI runtimes can shape on separate threads.
`two_ui_runtimes_shape_in_parallel` (`tests/text_context.rs`) checks that both
contexts repeatedly produce the reference layout; it makes no assertion about
OS scheduling or wall-clock overlap. The
`FontCollection` they share is fontique's shared mode: a registration takes
fontique's mutex and bumps a version, and each context re-reads the collection
under that mutex once, on its next shape; otherwise a shape costs one atomic
load (ADR-0416 §3 cites the fontique lines). `FontRasterizer` takes no lock
either: it owns its `FontRegistry` and scaler, is `Send`, and is used through
`&mut` by whoever owns the atlas, so it can rasterize on another thread while
shaping continues. A `ShapedParagraph` is immutable and `Send + Sync`; its
`FontBlob`s share the font bytes with fontique's cache and the registries that
hold them.

---

## Mapping decisions

### Numeric authority and finite measurement attempts are independent

`TextSizing` selects Fixed, validated Linear or captured Exact numeric answers.
An explicit override replaces that numeric authority while retaining the active
measurement attempt. The attempt lazily pins requests from every selected
capture, including cache hits and missing answers subsequently admitted. Its
finite working set can exceed each capture's bounded historical cache; dropping
or retiring the attempt releases its pins without withdrawing live geometry
leases. `TextSizing::begin_cohort` creates this retention capability without
granting numeric admission, and `TextSizing::begin_cohort_in` creates it in the
allocation of an attempt that `TextSizingCohort::retire` ended, so the runtime's
steady frames begin their attempts without allocating. Retiring advances the
attempt's generation: a policy minted for the retired attempt retains nothing in
the attempt that reuses its allocation
(`a_reused_attempt_allocation_retains_nothing_for_the_retired_attempts_policies`). The admission writer remains unique. Policies, numeric
stores, answer leases and cohorts share owner-local `Rc` ownership; short
`RefCell` borrows end before shaping, native evaluation or extensible iteration.
Neither sizing authority nor its preparation debt crosses to the raster thread.
`captured_attempts_retain_nested_sources_across_frontiers` and
`fixed_and_linear_attempts_retain_multiple_nested_sources` exercise actual dry
measurement across nested sources with zero warm retention. A measured painter
holds the answers it was measured at, for its layout, until it is laid out, changed
or dropped; the geometry a measurement copied out holds none, and retirement checks
distinguish attempt retention from an unbounded cache. ADR-0183 specifies the
cross-crate contract.

### Text measurements reject invalid requests without geometry

`TextLayoutError` describes ordinary admission and shaping failures. `shape`,
painter layout and measurement queries return a result; successful geometry and
the painter cache are published only after all required measurements succeed.
Checks cover the actual backend representation and final metrics, rather than
assuming finite inputs imply finite arithmetic. The `tests/text_unit.rs` and
`tests/text_painter_unit.rs` suites include narrowing boundaries, derived metric
overflow, real aligned-glyph ink bounds and valid recovery after rejection.
[ADR-0181](../../docs/adr/ADR-0181-fallible-text-and-layout-measurement.md) records
the consumer and frame contract.

### 1. Closed `DrawOp` enum, matched exhaustively

`DrawOp` has one variant per paint operation and no `#[non_exhaustive]`:
the engine's `dispatch_command` has no wildcard arm, so a new variant is a
compile error there until its `render_*` arm exists. That is the whole
contract — a producer-side variant count would only prove the producer
updated its own test. A trait-object command was rejected for the same
reason `flui_layer::Layer` is an enum: a `Box<dyn Drawable>` is a boundary
the GPU backend cannot translate.

### 2. `Canvas` keeps the `dart:ui` surface, and only that

`Canvas` is user-facing through `CustomPaint`, so `dart:ui`'s methods stay
even where nothing in the workspace calls them today (`drawPoints`,
`drawColor`, `restoreToCount`, `skew`, `drawPicture`, `drawRSuperellipse`, ...),
alongside FLUI's `draw_box_shadow` (`DrawOp::BoxShadow`, what `BoxDecoration`
records for its outer and its inset shadows, decision 27) and `draw_scene3d` /
`draw_card_scene3d` entry points (`DrawOp::Spatial`), `draw_line_mesh` (decision 28), and `draw_area_mesh` (decision 29). What is NOT `dart:ui`
and had no consumer is gone: the closure helpers beyond `with_transform` /
`with_clip_*` / `with_blend_mode` / `with_opacity`, multi-canvas composition,
clip-bounds queries (whose implementation answered for the last clip only
and ignored `ClipOp::Difference`), and `draw_shader_mask` /
`draw_backdrop_filter` with their `DrawOp` variants — masks and backdrop
filters are layers (`flui_layer::{ShaderMaskLayer, BackdropFilterLayer}`),
and the command-level copies had no producer and a second engine lowering.

Shader values carry paint inputs, not GPU byte layouts. Shader masks record a
terminal draw through the engine's ordinary gradient path; its typed instances
and stop buffers own GPU packing. The independent `Shader::to_mask_uniform_data`
serializer had no consumer and encoded only two colors, so it is removed rather
than maintained as a second ABI.

`BoxFit::apply` returns source and destination sizes. Comparing those sizes
cannot determine clipping: a contained image can scale up while showing the
whole source, so `FittedSizes` answers no clipping query; `scale_factor` keeps
its scalar contract.

### 3. No `DisplayList` mutation, no analysis layer, no trait pair

`DisplayList` exposes `iter`/`commands`/`len`/`is_empty`/`bounds`/`append`
as inherent methods. The sealed `DisplayListCore` + blanket `DisplayListExt`
pair had one implementor and no generic consumer — every import was there
to call `.len()` on a concrete list — and the filter/count/`stats`/
`with_opacity`/`apply_transform`/`filter`/`map`/`IndexMut` layer had no
consumer at all and broke the "immutable after recording" claim.

### 4. No `PaintingBinding`, no `ImageCache`, no `ClipContext`

`PaintingBinding` owned an image cache nothing read (the live decode cache
is `flui_widgets::image::decode_cache`) and a font-change notifier nothing
listened to; its one live accessor reached the process-wide font system,
which is gone (ADR-0092 §10 step 6a), and a registration goes through
`FontCollection::register_font`. `ClipContext` had no production implementor.

### 5. `Canvas::finish(self) -> DisplayList` stays infallible

Returning `Result` would put a `?` on every paint call site to report a
programmer error that is only a debug-time check; `save_count()` is there
for a caller that wants to check.

### 6. The zero-area background guard sits on the FILL, not on a caller

**Choice:** `BoxDecoration::paint` records no background — colour or gradient — when either
dimension of its rect is exactly zero. Border, shadow and image passes stay outside the guard.

**Why on the fill, not the class:** `ColoredBox` realizes as a `RenderDecoratedBox` with a
colour-only `BoxDecoration`, so one painter serves both widgets and a class-level guard would have
to pick one of the two to cover.

**Effect:** a zero-area `DecoratedBox` records no background. Identical pixels — a zero-area fill
rasterizes nothing either way — and one fewer display-list command.

**Alternatives:**
- Guard the whole decoration at zero size — rejected, and this is the edge case a class-level guard
  loses: a border on a degenerate box still draws lines, and a shadow whose
  spread gives it an area still shows. Skipping the decoration wholesale would drop them silently.
- Give `ColoredBox` its own render object so each class can carry its own guard — rejected as
  duplication for one boolean. `RenderColoredBox` exists but is `Leaf` arity, so it cannot carry
  the child a `ColoredBox` has.
- Signed comparison (`<= 0`) instead of `== 0` — rejected. A rect whose min exceeds its max is
  INVERTED, not empty, and this module deliberately normalizes those through `shortest_side`'s
  `.abs()`; the signed test swallows that whole case.

**Unasserted:** no test pins this.


### 7. `anti_alias` is a paint OPTION, not a `BoxDecoration` field

**Choice:** `BoxDecoration::paint` takes a `DecorationPaintOptions`, and
`RenderDecoratedBox` owns the flag. `BoxDecoration` is untouched.

**Why:** a decoration DESCRIBES an appearance and is `serde`-serializable here, while
anti-aliasing is a rasterization-quality hint that belongs to whoever is doing the rasterizing.
Serializing a rendering hint beside colours and radii would make the style data carry something
that is not style.

**Scope, stated:** the flag reaches the SOLID COLOUR fill and nothing else. Borders, shadows and
images keep the default because a `ColoredBox` has none of them, so nothing says
what they should do when it is off. Gradient backgrounds keep it for the same reason: a
`ColoredBox` has no gradient either, so the only reachable gradient is a `DecoratedBox`'s. (They COULD carry it — a gradient is a shader on an ordinary
fill paint since ADR-0066 — and deliberately do not.) `DecorationPaintOptions` is
`#[non_exhaustive]`, so growing it is additive if a consumer appears.

**It reaches the GPU, and that took wiring.** `Paint::anti_alias` had existed as metadata for a
long time with nothing reading it: `DrawBatcher`'s rect path never looked, and
`rect_instanced.wgsl` always applied `sdfToAlpha`, so a rect drawn with the flag off rasterized
identically. The batcher now marks the instance and the shader takes coverage from `step(dist, 0)`
instead of the smoothstep ramp. The flag rides in lane 1 of the existing `clip_kind` attribute —
no new vertex attribute, no stride change — with `0` meaning anti-aliased, because every
construction site zeroes that attribute and the opposite polarity would have silently turned AA
off everywhere. Each instance's `clip_id` indexes the segment's `@group(2)`
`ClipTable` independently of `RectInstance::aliased`, so setting a clip slot
never overwrites the paint's anti-alias flag.

**Alternatives:**
- `BoxDecoration::anti_alias` — rejected per the above. It is additive (`#[non_exhaustive]`) and
  would have avoided the signature change, which is exactly why it was tempting.
- A bare `bool` fourth parameter — rejected for boolean blindness at the call site:
  `decoration.paint(c, r, false)` does not say false what.
- A second `BoxDecoration::paint_aliased` entry point — rejected; two names for one operation, and
  it does not extend to the next option.

**Unasserted:** no test pins this.

**Test-support note:** the harness's paint summary
(`flui_rendering::testing::snapshot::summarize_paint`) now prints ` aliased` for a paint that opted
out, and nothing for the default. Printing it unconditionally would have added a constant to every
line of every snapshot and changed all of them at once; printing only the deviation keeps existing
snapshots untouched while making the opt-out visible to any test reading those lines.


### 8. A style's font families are resolved against the collection before they reach the shaper

**Choice:** [`src/text_layout/font_resolve.rs`](src/text_layout/font_resolve.rs) picks the families a
`TextStyle` is shaped with (`resolve_families`), instead of handing `font_family` and
`font_family_fallback` to Parley unchanged: those of them, in order, that the collection holds (spelled
exactly) or that are a generic; the sans-serif generic first where the style names no family, and alone
where none is held. Each grapheme cluster is set in the first of them that maps it, and then in the
collection's fallback order ([ADR-0505](../../docs/adr/ADR-0505-a-glyph-is-looked-for-in-every-family-its-style-lists.md)).

The absent names are left out because an unresolvable family lets an emoji face shape the **space** of an
ordinary Latin run at roughly 1.24 em instead of 0.25 (issue #927). A family the collection lacks sends
every cluster down the collection's fallback order; on a unix host whose first listed family
present is its emoji face (the unix common list ends in `"Noto Color Emoji"`), the letters, absent
from that face, fall through to the sans-serif family while the space, present in it, stays.
Handing Parley held families and generics alone closes it. cosmic-text, which FLUI shaped with until
ADR-0092 §10 step 5, reached the same face by a second route (an exact-weight filter that emptied
its candidate lists into an emoji-first tail) and needed a scanned emoji-forbidden fallback and a
weight snap besides; both left with it. Parley matches a weight within the family and synthesizes
a bold the family lacks (decisions 10 and 18).

The generic families a degraded style lands on are bound to a face that can set Latin text: with
`bundled-fonts` to Roboto (decision 16), and on a host scan to the first family of the platform's
common list the host carries that maps `'A'` and `' '` (`bind_generic_families`), so an emoji,
symbols or icon face never becomes a generic.

A family that adds no face to those before it is dropped, so a chain whose names all come to one face (Cupertino's
over the embedded faces alone) is one family to Parley and takes no list from the heap. Where the host holds
several of them (Segoe UI and Arial on Windows), the list is allocated at each shaping.

The first of the families gives the box and the baseline of every line of its span, whichever faces draw the
characters. A symbol shown alone has no neighbour to share a baseline with, so `RenderIcon` moves its glyph by
`TextPainter::first_glyph_drop` to where a line of the face that draws it has it.

Locked by `a_listed_family_supplies_the_letters_those_before_it_lack` (`tests/font_registration.rs`),
which reads the faces a mixed text is painted in, and the table `family_resolution`
(`src/text_layout/collection/tests.rs`). Its row `a_style_resolves_by_the_family_rule` pins the rule's answers. Its
row `a_missing_family_never_takes_its_space_from_an_emoji_face`
shapes `"Ao Bo"` styled `CupertinoSystemText` on Parley over a collection fed from a host whose
fallback order puts an emoji face first, and asserts letters and space in one face with the space
under half an em; handing Parley the unresolved name turns it red (the space lands in the decoy at
1.3 em). It is hermetic, because the face it needs — one carrying `' '` and no letters, with "Emoji"
in the PostScript name — is *generated*, not borrowed: `tools/decoy-face/generate.py` writes
`decoy-wide-space.ttf`, whose space advance is fixed at 1.3 em by construction.

The same generator supplies the probe faces (`probe-mono-{100,600}.ttf`, `probe-sans-400.ttf`,
`probe-variable-wght.ttf`, `probe-arabic-ligature.ttf`, `probe-kern-past-space.ttf`), because every
shipped font asset is a
single-weight, non-monospaced, static face; registration, generic-binding, host-feed and caret
tests load them.


### 9. Intrinsic widths are the whole text's, with room for an ellipsis

**Choice:** [`TextPainter`](src/text_painter/measure.rs) min and max intrinsic widths are read off the
shaping (`ParagraphLayout::content_widths`): the widest run no line may break in and the whole text on
the lines its hard breaks give it; a part that ends at a soft hyphen counts with the hyphen it shows. `max_lines` and the height of a box do not reach them. Where an
ellipsis may stand for some of the text, the least width has room for it, or for the whole text where
that is narrower. `layout`, `dry_size`, `intrinsic_height` and `dry_baseline` are cut as the layout is.

**Why:** the text a width of zero keeps is nothing, so a least width measured from the cut text was 0
for a text that is not empty (#1085). A box narrower than the ellipsis shows part of it, so a parent
that asks for the least width gets one where the cut can be read.

**Accepted trade-off:** `max_lines` does not shrink an intrinsic *width*. A parent that needs the size
of the cut text asks for a dry layout. Locked by `a_box_without_room_shows_the_ellipsis_alone`
(`tests/text_overflow.rs`) and `a_truncated_layout_caches_the_authored_intrinsic_widths`
(`tests/text_painter_unit.rs`). For the `RenderParagraph` intrinsics: **Unasserted:** no test pins this.

### 10. Synthetic bold adds the weight a face lacks

**Rule:** a face with no `wght` axis is emboldened at raster time when the
style asks for SemiBold (600) or heavier and the face is at least 100 lighter.
The run's `Synthesis::embolden_weight` is that difference, capped at 600
(`Synthesis::embolden_weight_for`). The face's weight is its `OS/2` weight
class; a class outside `1..=1000` counts as unknown and is not emboldened, and
a face with a `wght` axis reaches the weight through its instance and is never
emboldened. FLUI decides this from the run's requested weight, not from
fontique's suggestion, which emboldens only past 200 above the face.

**Choice:** `FontRasterizer` grows the outline by
`size * ratio * embolden_weight / 300` in total, the ratio interpolated
linearly from 1/24 at 9 px to 1/32 at 36 px and clamped outside: a Regular
drawn as Bold (300 added) grows by the whole width, a SemiBold by two thirds,
a Black by five thirds. The constants are the interpolation `SkScalerContext`
uses (`kStdFakeBoldInterpKeys` `{9, 36}`, `kStdFakeBoldInterpValues`
`{1/24, 1/32}`), recalled from Skia source and not checked against a clone.
The contour emboldener moves each point by its strength on each side, so the
strength passed is half the width. Colour (`COLR`, `SVG `) and bitmap glyphs are drawn
without the growth. `Synthesis::embolden_width` is the width at a size. A
glyph on `flui-engine`'s field route is rasterized at the canonical 48 px,
whose ratio is 1/32; the run's own device size may ask for up to 1/24, and the
glyph shader moves the field's edge outward by the remainder, half on each
side (the instance's edge bias), so bold text weighs the same on both routes.
The bias fades out where the field has saturated, so the slot's padding takes
no tint, and a segment holding a biased glyph leaves the early-Z compact path,
whose instance carries its depth in the lane the bias takes. A run drawn with
synthetic bold advances each grapheme (or ligature) by `embolden_width` at its logical size,
a layout quantity, so at a device scale other than 1 it differs from the
growth the rasterizer draws at the device size by the ratio's slope (about 12%
at 12 px and scale 2). The paragraph is shaped again with that width added to
the letter spacing of each span's share of the run, each span by its own
weight: fontique draws SemiBold and Regular on a Regular face from one
instance, so Parley shapes them as one run, and the spacing that differs
between them splits it, so paint reads each span's weight from a run of its
own. Line breaking, carets and hit-testing see the wider run, and `liga` and
`clig` are switched back on over spans that set no spacing of their own, since
Parley turns the optional ligatures off under any letter spacing; a style's own
features still win. A paragraph with no emboldened span is shaped once; one
with any is shaped twice.

**Flutter:** Skia's paragraph module emboldens when the wanted weight is at
least SemiBold and at least 200 above the face, and then by one width
whatever the weights (`modules/skparagraph/src/OneLineShaper.cpp`, Skia
main, read 2026-12-15; the revision Flutter 3.50.3 pins was not checked).
fontconfig's `90-synthetic.conf` emboldens a face of Medium or lighter asked
for Bold. Blink emboldens past 200 above the face; Gecko emboldens a bold
request on a face that supports no bold weight and widens advances by the
offset (`gfxFont::GetSyntheticBoldOffset`).

**Why:** the CSS threshold makes `FontWeight::W600` on the bundled Roboto
Regular paint heavier than W400, as Skia's paragraph rule does by its source,
and the strength scaled by the missing weight keeps 600, 700 and 900 apart,
where Skia draws all three alike. The widened advance keeps the face's side
bearings around the grown outline, as Gecko does, where Skia's fixed advances
let heavy synthetic weights touch.

**Alternatives:** fontique's rule (past 200 above the face; a SemiBold on
Regular paints Regular); Skia's fixed width at every heavier weight;
FreeType's `FT_GlyphSlot_Embolden` (about `size / 24` in total at every
size); no fake bold, as cosmic-text did. Bundled Medium and Bold faces of
Roboto were not taken: each adds about 300 KB to every app, and a variable
Roboto more.

**Accepted trade-off:** a paragraph with an emboldened run is shaped twice,
since which face a run gets and so whether it is emboldened is known only after
shaping; Parley takes no advance adjustment between the two. The advance
grows after every cluster, the line's last and spaces included, as letter
spacing does. A medium weight (500) on Regular paints as Regular. A face whose `OS/2` class understates the weight the platform matched
it by is emboldened again. The field route grows the edge symmetrically by
the remainder, where the rasterizer grows the right and top edges, so a glyph
drawn there is offset from where the grid draws it by half that remainder,
at most `size / 192` times the embolden scale. The strength is not yet
checked against Skia's source per platform.
Locked by `embolden_weight_is_the_weight_the_face_lacks` and
`synthetic_bold_grows_a_glyph_by_the_weight_it_adds`
(`tests/parley_oracle.rs`), `synthetic_bold_adds_the_weight_the_face_lacks`
and `synthetic_bold_advances_each_cluster_by_its_growth`
(`tests/text_paint_attributes.rs`), and the readbacks
`synthetic_bold_inks_more_than_regular` and `field_bold_inks_as_grid_bold`
(`flui-engine`).

### 11. The font collection is app-scoped and passed explicitly; each UI runtime shapes through its own context

**Rule:** the Parley path has one `FontCollection` per app, and each UI runtime
shapes through a `TextContext` of its own built from it. A face registered on
the collection reaches every context built from it, including ones built
before the registration. The collection offers no removal; a drawn face that grew
replaces its earlier file by itself, and its glyphs keep their keys (ADR-0644 §3).
This crate provides
both types; the runtime constructs them (the app's shared engine services hold
the collection, and each UI runtime owns a context built in its constructor,
ADR-0416 §2 and §3). Layout, intrinsic and dry queries measure through the
UI runtime's context (decision 14), and Parley measures (ADR-0416 §1).

**Why:** FLUI runs several UI runtimes on their own threads (ADR-0027, ADR-0091).
An ambient collection behind one lock makes every UI runtime's shaping wait on the
others, which is what the cosmic-text path's `FONT_SYSTEM` did until ADR-0092
§10 step 6a removed it, and is process-global state ADR-0097 retires. Passing the collection keeps it out of
any `static`; a context per UI runtime keeps shaping lock-free. Removal is left out
because a glyph key names its face by blob and must not outlive it
(ADR-0416 §2).

**Accepted trade-off:** a registration makes each UI runtime deep-copy the
collection's data once, on its next shape, and `register_font` itself clones
fontique's local collection data to get the `&mut` its registration takes,
rather than holding a FLUI lock over it. Putting the family into the
fallback lists (`RegisteredFaces`, ADR-0505) copies that data again, for a second entry of the faces and for each
of the two lists it writes: over 42 host families a registration took about 85 µs, and 30
without it. All are accepted because registration is
rare. The collection is the one registration door, and a registered face
reaches the collection alone: measurement, paint and carets read the one
layout shaped on it, so one registration reaches all three at the next layout,
and the host scan a collection was fed from is a value nothing reads again. The
collection judges the bytes on a scratch fontique collection before the shared
registration, which bumps fontique's version even for bytes with no family, so
a refused registration (no face, or a face with no `cmap`) changes nothing.
`FontCollection::check_font` gives the same verdict with no collection at
all, for the app to answer a registration made before its first window.
Locked by `two_ui_runtimes_shape_in_parallel` and
`a_face_registered_after_the_fork_shapes_in_every_ui_runtime`
(`tests/text_context.rs`), and `registration_contract`
(`src/text_layout/collection/tests.rs`).


### 12. Explicit direction is the bidi base direction and resolves alignment

**Rule:** `ParagraphSpec::direction` is the paragraph's bidi base direction
(Parley's `RangedBuilder::set_base_direction`), so Latin-first text under
`Rtl` is ordered as a right-to-left paragraph and Hebrew-first text under
`Ltr` as a left-to-right one. It also resolves `TextAlign::Start` and `End`
to explicit left or right alignment of each line in the allocated box
(ADR-0114).

**Why:** SkParagraph takes the paragraph direction from
`ParagraphStyle::textDirection`, and Flutter always passes the ambient
`Directionality`; a base direction inferred from the first strong character
lays out a right-to-left paragraph that starts with Latin or neutrals in the
wrong run order. The shaping cache keys on the direction, so a flip shapes
again. Locked by `the_direction_sets_the_base_direction_and_the_line_start`
(`src/parley_text/shape/tests.rs`).

### 13. `Color::lerp` interpolates in Oklab, premultiplied

[ADR-0149](../../docs/adr/ADR-0149-interpolation-contracts.md) item 2. Mixing
gamma-encoded sRGB channels darkens the middle of a transition (black to white
passes `rgb(128, 128, 128)`, which reads darker than half way); Oklab mixes
perceived lightness evenly, and black to white is `rgb(99, 99, 99)` half way.
Mixing each straight-alpha component on its own would also darken a colour faded
to transparent (transparent *black*). So both endpoints become premultiplied
Oklab vectors (`to_premultiplied_oklab`: `L`, `a`, `b` times alpha), mix, and are
divided by the mixed alpha (`from_premultiplied_oklab`), as CSS Color 4 does:
red to transparent stays red, `(255, 0, 0, 128)`. When the mixed alpha is zero
there is nothing to weight by and the components mix straight. `t = 0` and
`t = 1` return the endpoints exactly (the round trip through Oklab and `u8` is
not exact), each channel stays within the range its endpoints span and `0.0..=1.0` (a mix of
two Display P3 colours stays wide, one of two sRGB colours stays in sRGB), and a NaN `t` returns
the beginning.
`Color::lerp` clamps `t`; `Lerp for Color` is the same path without the clamp.
Everything that lerps a colour inherits it: `Tween<Color>`, border sides,
shadows, decorations and gradient stops. A spring over a colour runs on the same
Oklab vectors and converts back through `from_premultiplied_oklab`, which has no
endpoints to bound by: it keeps a channel outside `0.0..=1.0` and lands one within
half a code step of it in the range (`a_spring_keeps_a_display_p3_colour_wide`,
`flui-animation`). Locked by
`tests/color_lerp.rs`.

A gradient's colours are a `ColorRamp`: one or more stops, in order by the type, with the space and
the alpha they blend in, Oklab and premultiplied unless the ramp says otherwise
([ADR-0098](../../docs/adr/ADR-0098-owned-f64-geometry-values.md) §7), so a gradient passes the
colours `Color::lerp` does. `ColorRamp::encoded` is what a renderer interpolates, and `color_at`
the same ramp on the CPU; both clip a mix as `Color::lerp` clips it, whatever space it blends in
(`a_blend_leaves_srgb_no_further_than_its_ends`). Two ramps are interpolated stop by stop where
either has one, and blend as the first does up to the middle and as the second from there
(`a_ramp_on_its_way_to_another_changes_its_space_half_way`).

### 14. `TextPainter` measures through the context it is given

**Rule:** every measurement names the shaping scratch it uses; there is no
ambient collection to fall back on. A render object acquires a fallible text
loan from its complete mutable query context and passes its `TextMeasurement`
to the painter. Standalone context-taking methods enter the same implementation.
The painter's cache includes that context's collection and generation, the
effective numeric sizing authority and constraints.

**Why:** a UI runtime owns its text context (decision 11), and a UI runtime's layout
must measure with it rather than with whichever context is ambient. Passing it
makes the UI runtime visible in every signature that measures, which is what keeps
two UI runtimes' layouts apart (ADR-0416 §3). Keying the cache on the collection
closes the case a single ambient collection never had: one painter measured
through two collections.

**Accepted trade-off:** every signature that measures names the context or its
measurement loan, even where only one UI runtime exists. Text resources remain
explicit in every build (ADR-0416 §3, ADR-0183).
Locked by `measurement_follows_the_context_it_is_given`,
`intrinsic_widths_follow_the_context_they_are_asked_through` and
`a_registration_on_the_collection_invalidates_the_painter_cache`
(`tests/text_painter_unit.rs`), and at the
UI runtime level by `a_ui_runtime_measures_text_with_the_faces_of_its_own_collection`
(`crates/flui-runtime/src/ui_runtime/tests/text_context.rs`).

### 15. Carets, selection and hit-testing read the layout that measured

**Rule:** the painted glyphs, line metrics, carets, selection boxes, word boundaries and hit-testing all come
from one Parley layout on the UI runtime's context, and size, baselines and intrinsic widths from the
shaping in it: from its lines, or at a width that moved them from the sums Parley's breaker
makes of its clusters (ADR-0491), which are equal to the bit. A text on one line has its glyphs and
clusters copied out of that layout and drops it (ADR-0533), or has them shaped alone with what an earlier text in its
style told (ADR-0637, ADR-0638). `TextPainter`'s cache keeps
the `ParagraphLayout` beside the paragraph it paints, and the queries
(`parley_text/caret.rs`) answer in the painted box's coordinates: each
cluster edge uses the native aligned line offset and cluster advance, just
as `to_shaped` positions glyphs. This includes justified whitespace and lines
narrower than the allocated box.
Parley metrics are unquantized, so a baseline reaches the device grid once,
when its glyphs are placed (`round(baseline × scale)`). Parley's width
excludes trailing whitespace that hangs (`LineMetrics::hanging_advance`:
collapsible whitespace, the default, hangs; preserved whitespace that does not
wrap does not), and so does a line's `width` in the line
metrics; Flutter's max intrinsic width includes it (recalled, not checked
against a clone).

The painter shapes with:

- `OverflowWrap::BreakWord`, so a word wider than the line breaks between its
  glyphs while the min-content width stays the widest word;
- an explicit size on every styled run, the default 14 px where no ancestor
  sets one, so a run's letter spacing and line height apply at the size it
  shapes at (the `default_size` of `validate_request` in `parley_text/shape/spec.rs`);
- `max_lines` of zero as no limit (`TextPainter::set_max_lines`,
  `ParagraphSpec::max_lines`).

An empty paragraph measures one line of its style from the font: the line box
and the baseline a line of text in that style has (13.19 px at 14 px Roboto).
An empty span shapes no run, so the root's style, scaled as a run's is, is the
Parley paragraph's default style.

How the queries answer, and where that differs from Flutter (Flutter's
behaviour recalled from its `TextPainter` and SkParagraph, not checked
against a clone):

- **A caret is per scalar.** Parley splits a cluster of several scalars (a
  combining mark, a ZWJ sequence, a ligature) into one cluster per scalar,
  sharing the advance evenly, and `offset_for_caret` answers each scalar
  offset with its own edge: a proportional slice of the grapheme. Flutter
  snaps a caret to grapheme edges. FLUI does not, because a text store answers
  an input method's rect queries per scalar and platform selection is exact
  ([ADR-0090](../../docs/adr/ADR-0090-ime-pull-text-store-contract.md);
  [flui-widgets](../flui-widgets/ARCHITECTURE.md#platform-selection-is-exact-user-selection-snaps)).
- **A hit snaps to a grapheme.** `position_for_offset` takes the cluster
  under the point, the edge the point is nearer, and then the nearer of the
  enclosing ICU4X grapheme's two edges on the hit line, so a tap never lands
  between `e` and its accent or between CR and LF, as in Flutter. A hit past
  a hard break's cluster answers its start, since the position after it is on
  the next line.
- **Selection boxes follow bidi runs.** `boxes_for_selection` gives one
  box per stretch of adjacent clusters of one direction on one line, in visual
  order, each carrying its run's direction, as Flutter does; a hard break gets
  no box. A box is as tall as the line box, where Flutter's default
  `BoxHeightStyle.tight` uses the run's ascent and descent; FLUI has no box
  height parameter.
- **Affinity picks the side.** At a soft wrap `Downstream` puts the caret at
  the next line's start and `Upstream` at the previous line's end, as in
  Flutter; across a bidi run boundary it picks the run. After a hard break, a
  trailing one included, the caret starts the next line whatever the
  affinity.
- **A step to a side goes over what is painted there.** `TextPainter::step_to_side` and
  `LongTextPainter::step_to_side` take the stretch of one direction beside the caret, step on in the text
  or back in it by that direction, and stop at the latest where the stretch ends; Flutter 3.50.4 steps by
  offset (`_moveBeyondTextBoundary` in `editable_text.dart`). Past the end of a line the step goes on to
  the next line, or the one before, in one order for the whole text: as its first paragraph with a letter
  reads, so that no two paragraphs send a step back to each other. A paragraph reads
  (`reading_direction`) the way of its words and numbers where all read one way, else the text's own.
  Locked by `tests/side_steps.rs`.
- **What is hidden has a place, what is left out has none.** An offset an ellipsis stands for has its
  caret in the ellipsis, a hit on the ellipsis answers the nearer end of the range, and a selection that
  holds the range highlights it (ADR-0503 §5). An offset in the lines a limit without an ellipsis drops
  answers the kept text's end, and no hit answers an offset past it. The line metrics list the kept lines.
- **Line metrics** say where each kept line is painted in the paragraph's own
  box: `left` is the line's first painted x (so a short line aligned right
  starts right of 0), `hard_break` is true on a line that ends at an explicit
  break or at the end of the paragraph, as Flutter's `LineMetrics.hardBreak`
  documents, and false on the last kept line of truncated text. Flutter's
  `TextPainter.computeLineMetrics` also shifts them by the painter's paint
  offset; FLUI's `line_metrics` does not, where its carets and boxes do.
  (These two checked against `dart:ui`'s `text.dart` and the framework's
  `text_painter.dart` on flutter/flutter `master`.)
- **Word boundaries** come from ICU4X's word segmenter over the kept text, with
  FLUI's tie-break (a word beats whitespace on either side; between two words the
  following one wins). The layout's cluster flags come from the same segmenter but
  hold a space where the text has the CR of a CR LF (decision 18), so they are not
  read. The words of a script written without spaces are told by the dictionaries
  of the features `southeast-asian-words` and `chinese-japanese-words`, the first of which Parley
  is given too (`text_boundaries/dictionaries.rs`,
  [ADR-0627](../../docs/adr/ADR-0627-the-words-of-a-script-without-spaces-are-told-by-dictionaries-a-feature-brings.md)).
  Without the feature a character is a word (WB999) and a line of Thai ends where its
  width does. Parley's own `complex-scripts` stays off.
- **A CR before an LF** is shaped as a space (decision 18), so the rect of
  that one scalar is a space wide; only an exact input-method selection can
  land between CR and LF.

**Why:** a second shaper for carets was a second layout that could disagree
with the painted glyphs, and it did on multi-line text: the cosmic-text
layout compared global byte offsets with glyph offsets counted per buffer
line, so `"ab\ncd"` gave the selection `3..5` no box. One layout makes that
disagreement impossible.

**Accepted trade-offs:** a painter keeps the whole Parley layout (runs,
clusters, glyphs) of a text that is no label in its cache beside the shaped paragraph, text that never
gets a cursor query included: with the paragraph, about 66 bytes per char of
a 570-char paragraph (ADR-0092 gate 6, `benches/text_startup.rs`). The first cursor query places the kept lines' clusters once and
keeps them with the layout; a later query walks them without allocating, in
time linear in the paragraph's length. A long text that is edited is a `LongTextPainter`'s,
whose layouts are blocks of at most 16 paragraphs and 512 bytes, or of one longer
paragraph, and a query never shapes.

Locked by `tests/caret_contract.rs`: `a_combining_mark_is_one_hit_target` and
`a_zwj_family_is_one_hit_target` (per-scalar carets, grapheme hits),
`rtl_paragraph_carets_run_right_to_left`,
`mixed_bidi_boxes_carry_their_run_direction`,
`a_trailing_newline_puts_the_caret_on_the_empty_line`,
`crlf_is_one_break_for_carets`, `multi_line_selection_boxes_follow_their_line`,
`carets_sit_on_the_painted_glyphs`, `a_soft_wrap_caret_follows_its_affinity`,
`truncated_text_without_an_ellipsis_stays_in_its_kept_line`,
`line_metrics_index_each_line`, `caret_position` and
`two_space_run_word_boundary`; by `word_boundaries_agree_with_the_layouts_clusters`
(`src/parley_text/caret.rs`); by
`a_lam_alef_ligature_is_one_glyph_and_two_caret_stops` (decision 19); and, as
pixels, by `selection_highlights_the_second_line` in flui-engine's
`parley_runs_read_back`. `parley_metrics_round_to_todays_baseline`
(`tests/parley_metrics_oracle.rs`) pins width, height and the painted
baseline row against the numbers the cosmic-text layout measured, recorded;
`tests/parley_metrics_oracle.rs` pins that the measured height is the
painted paragraph's; `an_empty_paragraph_measures_a_line_of_its_style`
(`tests/text_unit.rs`) pins the empty paragraph;
`a_face_registered_on_the_collection_reaches_measurement_paint_and_carets`
(`tests/font_registration.rs`) pins that one registration moves all three.

### 16. With `bundled-fonts`, every generic family a host feed leaves bound stays Roboto

**Rule:** with `bundled-fonts`, every `FontCollection` holds the bundled
Roboto and binds sans-serif, serif, cursive, fantasy, monospace and system-ui
to it. A host feed (decision 17) binds only a generic the collection leaves
unbound, so it rebinds none of these. A host face of "Roboto" joins the
bundled family only at SemiBold or heavier, in a width and style the bundle
has, with a weight it lacks (ADR-0451), so a host's Roboto Bold joins and its
Regular, Medium, Light and Bold Italic do not.
Text whose style names no family, names "Roboto" or names a generic is
measured, painted and given carets in the bundled Roboto Regular on every host
below SemiBold; at SemiBold and heavier it takes the host's heavier Roboto
where one joined, and otherwise paint synthesizes the weight on Regular
(decisions 10 and 18). Without `bundled-fonts` an unbound generic takes the
host scan's pick (decision 8).

**Flutter:** the default family is the platform's (Segoe UI on Windows, the
system font on Apple platforms, Roboto on Android). Recalled, not checked
against a clone.

**Why:** every collection binds its generics to the bundled Roboto, the
standalone and bundled-only ones included. Were the host-fed collection's
generics the host's, default text would measure in Roboto on a bundled-only
collection and in Segoe UI, Arial or DejaVu on the app's; bound to Roboto,
default text is the same face on every host and in every collection.

**Accepted trade-off:** on every desktop host:

- default text is Roboto; an app that wants the host's face names the family,
  which the fed collection measures in that face (decision 17);
- a weight from SemiBold up in the default family, in "Roboto" or in a generic paints in
  the host's own heavier Roboto where the host has one, and otherwise as Regular
  synthetically emboldened by the weight it lacks, wider than Regular by the advance the
  bold adds (decision 10), so bold text measures differently on a host with Roboto Bold
  (ADR-0451); a medium weight paints as Regular;
- `monospace` is the proportional Roboto, so `RenderErrorBox` and
  `flui-material`'s error style lose their fixed pitch.

Locked by the default-family, monospace and bold rows of
`parley_metrics_round_to_todays_baseline` (`tests/parley_metrics_oracle.rs`),
which fail when a row measures in another face than the bundled Roboto
Regular; by `a_host_face_joins_a_bundled_family_with_a_weight_it_lacks`
(`src/text_layout/collection/tests.rs`), which feeds a host "Roboto" at 300, 400, 500,
700 twice and as a variable face and fails when 300, 400 or 500 measures in a
host face or 700 is not shaped on the first host Bold; by
`only_a_family_this_build_embeds_takes_a_host_face` (same file); and by
`a_missing_path_is_skipped_and_the_feed_completes` (same file), which fails
when the feed rebinds a bound generic.

### 17. The app's collection is fed from one host scan, with FLUI's fallback lists

**Rule:** the app's `FontCollection` is fed from one `HostFonts::scan`, once
per app: flui-app's shared engine services build it with the bundled faces
(`FontCollection::with_host_feed`) and run the returned `HostFontFeed` on a
thread of its own, which scans and feeds what `FontCollection::with_host_fonts`
would, then raises the generation once if that changed the collection, and on
unwind (ADR-0416 §7; `a_feed_that_adds_nothing_leaves_the_generation_alone`).
The feed keeps what it delivered in its `HostFaceCache`: a development restart
builds the later application's fresh collection from it, with no second scan,
and one built before the feed lands is the collection the feed then feeds
(ADR-0393 §4; `a_collection_from_the_cache_holds_the_hosts_faces_alone`,
`a_collection_from_a_waiting_cache_is_the_one_fed` and, in `collection/tests.rs`,
`a_collection_from_the_cache_holds_the_hosts_answer`). That build reads each
source on a scratch collection first, as the feed does, since it may register
a source the feed skipped (its family was held then); a rebuild that panics
anyway is contained by the restart, which keeps the earlier collection.
Each source is read once on a scratch collection before it is registered, so
a file that panics on every read is skipped; a file replaced between that
read and the registration is not covered. The scan is fontdb's: the platform's font
directories, and fontconfig's configuration where there is one. The
collection holds the bundled faces, then every face the scan found whose
family it does not already hold, or whose family is the bundled Roboto and
which adds a SemiBold or heavier weight to a style Roboto has (decision 16), and that is
not "Material Icons" or "CupertinoIcons" (ADR-0397 §2: an icon draws the face
the build embeds or the app registers, never a host copy), read from the same
files. A generic it
leaves unbound takes the scan's pick for it, system-ui taking sans-serif's
(decision 16). A style's families are resolved by one rule, `resolve_families`
(decision 8), over the families the collection holds, spelled exactly:
fontdb matches names exactly, so the rule narrows fontique's
case-insensitive lookup (`holds_exactly`), and `"segoe ui"` degrades to the
sans-serif generic. Past those families the collection walks one fallback order,
`FallbackChain`: each script's list for the host platform, then the
platform's common list, then the sans-serif generic's family. The emoji
generic is the platform's colour emoji faces (`fallback_tables::emoji`), then the registered ones,
then the common list (ADR-0270): the common lists reach a text face that maps
emoji in monochrome first (unix's DejaVu Sans). The lists are FLUI's
(`fallback_tables`, per platform, keyed by ISO 15924 code, ported from
cosmic-text 0.19 and checked against lists recorded from it); the host locale (`sys-locale`) picks the Han
list. The host's own answer goes ahead of those lists (ADR-0271): a
`SystemFallback` the platform layer computes on the feed's thread
(`HostFontFeed::with_system_fallback`) names faces per script, for emoji and
for any script, by file or by family. Each script's order is then the host's
list, FLUI's list, the host's common list, FLUI's common list and the
sans-serif family, and past them the faces the application registered (`RegisteredFaces`, ADR-0505): one list
holds these, the default one of Han characters, which fontique walks after that of any other script. A face the
host names with colour glyph tables enters the
emoji generic only. The feed hands on the collection's one `FallbackOrder`,
which installs a later answer (a new locale) and raises the generation once
per change. `FontCollection::new()` stays bundled-only, for standalone contexts,
tests and the hot-reload plugin, and falls back to Roboto, then to what was registered, for every script.

A host that hands out no files of its faces but draws with them (`FontCollection::set_host_glyphs`, ADR-0644)
ends that order: before a text is shaped, the clusters no face of the collection draws are measured by it and written
into a **drawn face** (`drawn_face/`), a font whose table `FLdr` says what each glyph stands for and which has no
outlines. A collection has one for each script at each weight, which grows, and one for emoji. The rasterizer asks the
same host for the pixels of such a glyph (`glyphs/drawn.rs`).

**Why:** the app's text must find the host's faces. Over a bundled-only
collection, text the bundled faces do not cover had no face: `你好世界 emoji
😀` at 16 px measured 82.77 px where the host's faces give 134.01 px on
Windows, and Cupertino's chain, which the host resolves to Segoe UI, measured
in Roboto (163.29 px against 161.16 px). fontique's own `system` scan reaches
`windows`, which tier S forbids, and a hand-rolled scan would save the 6 ms
of a 43 ms startup cost that is mostly the feed (ADR-0092, gate 6), so the
scan is fontdb's. Flutter's engine collection resolves through the platform
font manager (recalled, not checked); FLUI keeps one layout for measurement,
paint and carets, so one set of lists, FLUI's, decides the face everywhere.

**Accepted trade-off:**

- fontique has no walk over every other face: a character no face of the
  script's list, the common list, the sans-serif family or the application covers measures
  and paints as notdef. The host oracle skips such text.
- Family names match exactly, where CSS matches them without regard to case:
  a style must spell a family as the fonts name it.
- Parley appends the Han fallback to every cluster's fallback families
  (fontique `Query::set_fallbacks`), so such a character may measure in the Han
  fallback face.
- fontique keeps a list of its own for some languages of a script (Persian, Marathi, Yiddish), and
  answers for one nobody wrote with none of the script's faces, so each is written with the script's
  list (`language_lists`). A language fontique adds fails
  `every_language_fontique_tells_apart_is_written`.
- The default Han list is picked for the whole process from the host locale, by its
  language, script and region subtags: `ja-JP` gets the Japanese faces,
  `zh-Hant` and `zh-TW` Taiwan's, `zh-HK`, `zh-MO` and Cantonese (`yue`) Hong Kong's, and every
  other locale the Simplified Chinese ones. cosmic-text matched the tag whole,
  so a host reporting `ja-JP` (every real one: `sys_locale` gives a region)
  got Simplified Chinese glyph forms; FLUI does not keep that. A text whose
  language has Han faces of its own starts with those ahead of that list (ADR-0574 §3). The host is
  asked in its own locale only, so where FLUI's table names no faces, as on Android, Japanese and
  Korean start with the ones the host draws kana and hangul with, and Chinese keeps the host's list.
- Android's platform common list is empty, so the collection falls back to the
  sans-serif family alone there; unverified, since Android is clippy-only here.
- A family name fontdb records in another language only (fontique keeps the
  English or first name) is not found by the family rule's exact match.
- A host face of the embedded Roboto joins it only with a width, style and
  weight the bundle lacks, so the bundled Regular is never replaced and bold
  text takes a host's Roboto Bold (ADR-0451); a family the app registered
  takes no host face. Material Icons and
  CupertinoIcons are never fed, embedded or not (`EMBEDDED_ICON_FAMILIES`):
  an icon draws the face FLUI pins or the one the app registers, never the
  copy a host happens to have; an app that wants a host's own icon font
  registers it under another family name.
  A style naming either family on a collection that holds no such face logs one
  warning per collection and family naming the feature (`report_missing_icon_face`).
- The first frame renders with the bundled faces; the host's arrive when
  the feed lands, and text measured before is laid out again then, as after
  a registration. A family the collection holds when the feed starts takes
  no host face, except the bundled Roboto, which takes a SemiBold or heavier
  weight in a style it has (ADR-0451); one the app registers while it runs
  may also take the host's faces of that name.
- The feed adds one file per registration, so fontique's lock is held for
  one file at a time, and reads each source on a scratch collection inside
  `flui_foundation::panic::catch` first: a source that panics or holds no family is skipped
  instead of poisoning the shared lock. The generation rises once when the
  feed ends, even on unwind.
- A face registered after the feed reaches the collection alone, through
  `FontCollection::register_font` (decision 11).

Locked by `measured_width_equals_painted_width_on_host_faces` and
`every_family_the_host_scan_finds_resolves_in_the_collection`
(`tests/host_faces_oracle.rs`, host-dependent: a row whose text no listed
family covers is skipped, the Latin rows, a mis-cased family and a family the
host names exactly among them, never are),
`fontique_fallbacks_follow_the_chain_in_order`,
`the_sans_serif_family_ends_every_script_fallback`,
`the_emoji_generic_starts_with_the_colour_faces`,
`the_host_answer_precedes_the_tables`,
`platform_tables_match_the_recorded_lists`,
`a_platform_chain_picks_han_by_locale`,
`a_han_character_is_drawn_in_a_face_of_its_language` (`src/text_layout/collection/tests.rs`),
`every_language_fontique_tells_apart_is_written`,
`a_language_with_no_faces_of_its_own_keeps_its_scripts`,
`han_of_a_language_starts_with_its_faces` and
`a_language_is_shaped_under_the_tag_of_its_faces` (`src/text_layout/fallback_chain.rs`),
`a_registered_face_draws_what_no_other_has` (`src/text_layout/collection/tests.rs`),
`a_glyph_the_named_family_lacks_measures_in_roboto_on_the_bundled_collection`
(`src/parley_text/shape/tests.rs`),
the table `family_resolution` (`src/text_layout/collection/tests.rs`: the rule's
answers over a collection, and the emoji face a host fallback order puts
first kept out of a Latin run),
`a_missing_path_is_skipped_and_the_feed_completes` and
`a_source_that_panics_is_skipped_and_the_collection_stays_usable`
(`src/text_layout/collection/tests.rs`), and `tests/font_registration.rs`
(one generation step per feed, no host
face added to a family held when the feed starts, the host's answer reaching
a script no table names, and a rescan swapping the order once per change).

### 18. Text crosses the display list as `ShapedParagraph`, with its own face table

**Rule:** `DrawOp::Paragraph` carries an `Arc<ShapedParagraph>` built from the
Parley layout that measured the paragraph. Each run names its face by an
index into the paragraph's own table of `FontFace`s, each a `FontBlob` (the
font bytes, shared, and the blob id a `GlyphKey` names them by) and a face
index. Glyphs are ids with logical positions; the subpixel bin, the device row
and the raster size are computed at placement (`ShapedRun::placed_glyphs`),
under the transform the paragraph is replayed with. Variation coordinates
travel raw and are interned by the raster side's registry
(`FontRegistry::prepare_run`), whose `VariationId`s mean nothing to another
registry. Native line alignment places each line within the allocated box;
explicit direction resolves Start/End while center/right/justify retain their
own placement rules. The paragraph's tables (faces, runs, glyphs,
coordinates, spans) are `SmallVec`s whose inline capacities fit a short
one-line label in the bytes the boxed slices took, so painting such a label
allocates the `Arc` alone (its text is a `SharedText`, held in it up to 23 bytes); a larger table spills to
the heap whole. `ParagraphLayout::shaped_with` builds them
(`parley_text/shape/display.rs`), and `perf_scaling_a_label_change_costs_the_same_on_any_tree_size`
holds the count.

**Why:** a retained layer replays a picture recorded frames earlier, so a
table of the blobs this frame's recorders named would miss a replayed
paragraph's faces; a paragraph that carries its faces is complete by
construction, for the cost of one shared handle per distinct face per
paragraph. Holding the handle also keeps fontique's weakly cached blob, and so
its id, alive while a paragraph or an ordinary raster registry names it.
The default registry retains the shared source, preserving fontique's weak
source-cache identity across pruning. A plugin rasterizer instead uses
`FontRegistry::with_owned_sources` through `FontRasterizer::with_owned_fonts`:
it copies each newly registered face into concrete `Arc<[u8]>` storage, retaining
neither the source's erased `AsRef` vtable nor a borrowed slice into an unloadable
image. The plugin source can retire after registration.
`registered_fonts_release_the_source_and_keep_rasterizing`
(`tests/parley_oracle.rs`) uses the owning rasterizer,
drops a custom font source and then rasterizes its first glyph, checking the
bitmap and absence of calls back into the retired source.

The public `SubpixelBin::split` tuple saturates out-of-range positions,
including infinities, to an integer endpoint with a zero bin; NaN keeps its
specified zero result. Actual `ShapedRun::placed_glyphs` instead omits non-finite
or unrepresentable device coordinates, so saturation never moves a glyph onto a
visible edge. The exact `i32::MAX` bound is checked in `f64`, since converting
that bound to `f32` rounds it up to the inadmissible coordinate 2^31.
Baseline rounding, the origin's whole row and the floored vertical offset are added in
`f64` before checking the final row: large cancelling terms may still place a
glyph at a valid device row. Bitmap-bearing arithmetic remains the engine's
responsibility. Public tests in `tests/parley_oracle.rs`
(`placed_glyphs_keep_representable_extremes_and_hinting` and
`placed_glyphs_keep_cancelling_vertical_coordinates` among them)
exercise the tuple policy and actual paint-produced paragraph placement.
The bin and the device row depend on the device transform, which only the replay
knows. Line breaking retains its wrap cap, while alignment uses the actual
allocated width: the larger of the minimum width and widest kept content
line. A loose finite wrap cap does not force the paragraph to fill it.
Parley's public `BreakLines::set_prior_line_width` supplies that separate
alignment width during a second line-break pass over the same shaped data;
then native alignment runs once (ADR-0114).

**Accepted trade-off:** paint follows Parley where it differs from the
cosmic-text paint it replaced:

- Synthetic bold reaches paint (decision 10): a weight from SemiBold up on
  the bundled Roboto, which has only Regular, paints emboldened by the weight
  it lacks, where cosmic-text painted Regular
  (`synthetic_bold_inks_more_than_regular`).
- Hard breaks are Parley's: a trailing `\n` or U+2029 adds an empty line
  (`"A\n"` is two lines, the owner's choice; `a_trailing_newline_is_a_line`);
  U+2028 and `\r` break (`a_line_separator_breaks`,
  `latin_breaks_at_a_line_separator`, `cjk_breaks_at_a_line_separator`,
  `colour_emoji_on_line_two`); CR LF breaks once, as `\n` does, so
  `"A\r\nB"` is two lines: Parley would break at the CR and again at the LF,
  so the painter hands it a CR directly before an LF as a space, the CR's
  one byte, and every byte offset into the layout still indexes the text
  (`crlf_breaks`, `crlf_puts_b_on_line_two`; ADR-0416 §1);
  U+0085 does not break (`next_line_does_not_break`).
- Fallback is per cluster over the collection's fallback families, where
  cosmic-text walked per word, so a mixed-script run can pick another face.
- An `Rtl` line ends at its box's right edge
  (`arabic_rtl_right_aligns_each_line`).
- Snapshots print the requested weight, not the weight cosmic-text snapped
  to: a W500 or W700 run on the bundled Roboto reads `weight=500` or
  `weight=700`.
- The ellipsis is shaped on Parley apart from the text and measured with the line it stands in, so the
  painted line does not overhang the measured width
  (`truncated_paragraph_paints_what_it_measured`, `tests/text_overflow_unit.rs`).

The raster side's registry is append-only and keys a face by its blob's id,
not its bytes: every `FontCollection` build and every `register_font` wraps
the bytes in a new blob, so registering the same file again, or building a
second collection over the bundled faces, adds one more face to each
painter's registry and rasterizes its glyphs again under new keys; neither is
released while the painter lives. The growth is bounded by how often an app
registers or builds a collection, not by frames.

The ink bounds a damage extent is built from grow by the synthetic bold and
oblique the rasterizer applies (`paragraph_extent_covers_every_rasterized_glyph`,
`tests/damage_extent.rs`, whose oracle is the rasterizer itself). The baseline
rule is pinned against cosmic-text's rows by
`parley_metrics_round_to_todays_baseline` and read back by
`a_2x_baseline_row`; the readback rows are `parley_runs_read_back`
(`flui-engine`, `src/tests/paragraph_readback.rs`).

### 19. A ligature is one glyph and one caret stop per scalar

**Rule:** a ligature the face forms (lam + alef under `rlig`, `fi` under
`liga`) is painted as the one glyph the face gives and measured by that
glyph's advance. Carets stay per scalar (decision 15): the caret between two
of its components sits inside the ligature, the ligature's advance shared
evenly between them, and a hit inside it answers the nearest of those stops.

**Why:** the face decides what a ligature looks like and how wide it is, so
the measured width is the painted width only if both read the shaped glyph.
A caret is placed between scalars the user edits, and a lam-alef is two
letters to the user, so the ligature cannot be one stop; an even split is the
only position the face gives no reason to prefer against. Parley reports a
ligature's components as clusters of their own, sharing its advance, and
`caret.rs` places those clusters; a cluster that still spans several scalars
is sliced in proportion to its bytes (`PlacedCluster::x_at`).

**Accepted trade-off:** the removed text spike measured its `arabic_mixed`
corpus as 406 glyphs on Parley and 407 on cosmic-text (ADR-0092 gate 2). Both
differences are recorded here, not shaping defects:

- The count is face choice. cosmic-text's sans-serif named Open Sans, which
  the Windows host lacked, and fell through to Segoe UI; fontique's named
  Arial. Segoe UI draws lam-alef as two glyphs, Arial, Tahoma and Times New
  Roman as one ligature; on one face both shapers count the same. In FLUI
  the face comes from the family rule and the fallback tables, and
  measurement and paint read one layout.
- On a ligating face cosmic-text tagged the ligature glyph with the lam's
  byte and Parley tags it with the alef's cluster, the lam a component
  cluster with no glyph of its own. Carets read clusters, not glyphs, so both
  stops remain.

Locked by `a_lam_alef_ligature_is_one_glyph_and_two_caret_stops`
(`tests/caret_contract.rs`), on `FLUI Probe Arabic`
(`assets/fonts/probe-arabic-ligature.ttf`, generated by
`tools/decoy-face/generate.py`): four glyphs, the four advances measured,
the middle caret at the midpoint, each quarter of the ligature answering its
nearest stop.

### 20. Serialized paint values pass the constructor's admission rules

`Image` deserialization uses `try_from_pixels`: a serialized buffer must match
the checked `width * height` times its `pixels`' bytes (`Rgba8` when the wire names none),
including zero-sized images, and an `Rgba16Float` channel must be finite with its alpha in `0.0..=1.0`.
Serialization preserves the existing dimensions and byte-array representation.
`deserialized_images_validate_rgba_dimensions_and_data` in `tests/value_unit.rs`
checks rejected lengths and dimensions followed by a valid round trip.

`ImageTransform` and `CubicResampler` deserialization both route through `try_new`:
`ImageTransform` checks finiteness and invertibility, while `CubicResampler` checks
finiteness, `0.0..=1.0` bounds and canonicalizes `-0.0` to `+0.0` so bitwise `Eq`
and `Hash` agree.

`FilterLength`, `FilterAmount`, `UnitAmount` and `ColorMatrix` deserialize through `try_new` too, which
refuses a number that is NaN or infinite with `NonFiniteParameter`; a negative length is zero and an
amount past an end of `0.0..=1.0` is that end (`a_filter_parameter_that_is_not_finite_fails_its_read`).

`Path` deserialization replays commands through its builders. The wire carries the
constructor's hint and the offset the shape was moved by before its curves were built. A
shape hint is retained only when the corresponding canonical constructor, moved by that
offset, reproduces those commands exactly; submitted geometry remains authoritative. The
engine uses shape hints to choose analytic fills and shadows, so an unrelated
hint must not replace a polygon's silhouette. `deserialized_paths_keep_geometry_authoritative`
checks a triangle carrying another shape's hint, and
`serialized_factory_paths_preserve_their_shapes` checks exact commands and hints of factory
shapes and of a rounded rectangle moved before it was read through a lossless value round
trip, and geometry and containment after a JSON string round trip (both in
`tests/value_unit.rs`, enabled with `serde`). A path whose move was applied to built curves, or
a format that changes floating-point coordinates, may discard the hint even when the
geometric difference is tiny: no tolerance keeps a hint safe under any later transform, so
retaining the submitted geometry takes priority over keeping an analytic rendering
shortcut; no approximate hint admission is used.

---

### 21. Hidden borders contribute neither paint nor neighboring edge insets

`BorderStyle::None` skips uniform rectangle and circle borders and contributes
zero width to a border whose sides differ. The shared border
painter applies the same rule to table outer edges. The existing handling of
zero-width solid borders is unchanged; it is distinct from a hidden style.

`tests/decoration_unit.rs` covers this through
`hidden_uniform_rectangle_borders_do_not_paint`,
`hidden_uniform_circle_borders_do_not_paint`, `hidden_table_borders_do_not_paint` and
`hidden_edges_do_not_shorten_visible_neighboring_edges`: positive hidden widths
draw nothing, while a visible neighboring edge spans the full box height.

### 22. Gradient interpolation validates its geometry and preserves discontinuities

A gradient's colours are a `ColorRamp`, whose stops are one or more and in order, so an
interpolation has only its geometry to refuse: all three gradient kinds reject non-finite
geometry or interpolation fractions, and negative input radii, before the equal-input shortcut.
Repeated stops are a hard edge. Their left and
right colors remain separate output stops at the same position; interpolation
samples both limits with `slice::partition_point`, rather than approximating a
left limit with an epsilon. Ordinary stops still merge into one ordered union.

The public `tests/value_unit.rs` scenarios `gradient_geometry_rejects_invalid_inputs_before_equal_shortcuts`
and `nan_gradient_interpolation_is_rejected` cover refusal and the next valid call.
`an_interpolated_gradient_keeps_its_hard_edges` pins, for each kind, both colors of a red-to-blue
hard edge interpolated toward black.

Finite gradient positions, focal points and signed sweep angles extrapolate
outside `0..=1`, consistent with the unbounded geometry contract in ADR-0149.
Radii extrapolate with a zero lower bound. Circle positions, radii, reciprocal
scale and circle differences must survive `f32` packing after shared unit-box
normalization, rather than restricting the raw radii. Fragment-coordinate
subtraction and the radial quadratic must retain their nonzero values and
equation sign. Sweep centers are refused only when impossible even at the
smallest nonzero packed box dimension; larger raw centers can remain valid in
small boxes. Extrapolated sweep spans must retain their scale after phase-reduced packing.
The engine still validates the resolved bounds, normalization and equation. Colors blend as the ramp
says, each channel clipped to the range the two span with `0.0..=1.0`;
stop positions retain the sampled union rather than inventing correspondence
between lists of different lengths. Arithmetic preserves representable results
when endpoint subtraction overflows, and refuses non-finite output.
Independent interpolation of direction, angle and focal-center spans
detects translation-induced distortion beyond the renderer's relative precision.
Compensated endpoint differences retain finite residuals when large spans cancel,
so zero intended spans are validated too. Linear projection packing is deferred
until the actual paint bounds are known. A successfully extrapolated decoration retains its bounded
endpoint until paint can check the actual bounds-local linear coefficients and
shader arithmetic, normalized radial circles and equation, or sweep center.
If those checks fail, paint resolves the bounded endpoint. Geometry resolves in
the decoration rectangle, while packing is checked against the dispatched
silhouette bounds, including the engine's narrowed circle radius.
Chained extrapolations retain the terminal bounded fallback. Interior lerps
interpolate terminal fallbacks with the same color mixing and lone-gradient
alpha fading as their raw gradients, including identical endpoints. If raw
interpolation refuses, the terminal mix is used directly. The fallback
travels with cloned and serialized decorations; replacing the
gradient through its setter clears it, and direct field replacement is checked
against the original extrapolated gradient before the fallback is used.
The image blend a lerp keeps (`styling/lerp_retained.rs`) follows the same rule: it is painted
while `image` equals the image the lerp published, and it is not serialized.
`BoxDecoration::lerp` forwards the raw fraction for paired gradient geometry;
its other fields keep their bounded interpolation and exact endpoint behavior.
Outside the interval, it preserves the selected endpoint's color/stop ramp so
merging disjoint ramps cannot exceed the renderer's stop limit.
If extrapolation is unrepresentable, the infallible decoration producer falls
back to bounded gradient interpolation. Radial interpolation refuses coincident
nonzero circles, which the renderer cannot represent; negative radius overflow
still reaches the finite zero lower bound.
`gradient_packing_preserves_extrapolated_geometry` covers the sweep-center,
sweep-span, radial quadratic and fragment-coordinate cases.
`decoration_gradient_falls_back_after_bounds_scaling` records the public paint
producer's raw overshoot in a small box and bounded endpoint in a tall box,
including replacement and serialization behavior.
`decoration_gradient_centers_fall_back_after_bounds_scaling` covers sweep-center
packing and radial quadratic underflow after resolving tall paint boxes.
`decoration_silhouette_and_terminal_fallback` covers circle bounds and chained
extrapolation; `decoration_endpoint_ramp_preserves_stop_limit` keeps a
renderable endpoint ramp while geometry extrapolates, and
`decoration_linear_overshoot_resolves_in_small_box` retains directions that
only become packable after resolving a small box.
The public `tests/value_unit.rs` scenarios `gradient_geometry_preserves_overshoot`,
`decoration_gradient_geometry_preserves_overshoot`,
`gradient_geometry_rejects_invalid_inputs_before_equal_shortcuts`,
`gradient_geometry_checks_intermediate_and_output_overflow` and
`gradient_domains_keep_zero_radii_and_signed_angles` and
`radial_overshoot_refuses_coincident_nonzero_circles` pin these boundaries.

### 23. Text styles reach Parley's spacing and OpenType setting properties

Word spacing, feature lists and variation lists are applied alongside size,
weight and letter spacing, both for paragraph defaults and span ranges. Parley
owns the converted lists for the builder; measurement, painted runs and caret
queries continue to share the resulting layout.

OpenType tags are admitted by Parley's `Tag::parse`. Feature values must fit
`u16`; variation values must remain finite when narrowed to Parley's `f32`
coordinate space. Invalid entries are ignored individually, so they cannot
override earlier valid settings. An empty admitted list supplies no override.
Unknown valid features and axes are interpreted by the font and shaper.

The public `tests/text_unit.rs` scenarios
`root_word_spacing_reaches_measurement_paint_and_carets` and
`span_word_spacing_reaches_measurement_paint_and_carets` pin an eight-pixel
increase across two spaces. `font_features_change_the_measured_and_painted_glyphs`
disables the generated Arabic face's lam-alef ligature, checking five painted
glyphs and their measured advances.
`font_variations_select_the_painted_run_instance` selects opposite sides of the
generated `wght` axis and reads the painted run's normalized coordinates; that
fixture has no outline deltas, so the test makes no width or rasterization claim.
`an_invalid_open_type_tag_is_refused_when_built` pins that a tag the shaper would refuse is
refused when the author builds it, and `invalid_font_variations_do_not_replace_valid_settings`
that a non-finite axis value leaves the valid settings in place.

A phrase off the baseline (`BaselineShift`, ADR-0580) is a font size, a line height of zero and a length of
Parley's `VerticalAlign`, computed for each shifted span as the text is shaped (`parley_text/shape/shifted.rs`)
from the `OS/2` table of its first face. The strut and the line boxes of an explicit height read the size the
style states, not the smaller one.

## Open items

- **`Save`/`Restore` carry a `TransformId` nobody reads.** Every `RecordedOp`
  stores a 1-word `TransformId`, the scope markers included; a marker-only
  variant would save one `usize` per scope at the cost of splitting the uniform
  `RecordedOp` array.

### Font fixtures and distribution provenance

Font-selection regressions use a generated FLUI Probe Sans family instead of a
restricted third-party test font. Its static, non-monospaced W400/Normal metadata
keeps the fallback tie with Roboto intact, and explicit `A`, `B`, `o`, and space
coverage gives the `Ao Bo` probe real glyph IDs and positive advances. Empty
outlines are sufficient for shaping metrics; no rasterization claim is made.
No test loads it: the load-order regression it was made for is **Unasserted:** no test
pins this. The `font_assets` tests of `tests/font_assets.rs` still use its bytes and its generator entry.

`assets/fonts/inventory.toml` binds each font to reviewed bytes, source provenance,
and complete local license/attribution texts. The `font_assets` tests (`tests/font_assets.rs`) discover
unlisted fonts, checks hashes/notices, regenerates all fixtures into a temporary
directory, and checks Cargo package file selection. This is a Rust test-fixture
and packaging decision; it changes no shaping contract. It also
does not solve registry dependency cycles or certify complete release archives.

### Per-line allocation alignment

Alignment changes invalidate the painter's cached layout and paint paragraph,
so carets and selection cannot observe positions from the previous alignment.
Intrinsic widths are recorded before justification changes cluster advances.
The `caret_contract` public family covers unequal-line tight center/right,
loose and unbounded allocation, RTL Start/End, trailing whitespace, soft-line
justification with an unstretched original-final line, hard-break controls, cache changes
and kept ellipsized lines. Its named rows include
`centered_lines_use_the_tight_allocated_box`,
`loose_centered_lines_stay_inside_the_measured_box`,
`justification_expands_soft_lines_but_not_the_final_line`,
`alignment_change_replaces_cached_positions` and
`ellipsized_lines_align_only_the_kept_text`. Native Hebrew RTL rows check both
selection edges, carets, hits and painted glyph shifts independently of source
order. `a_last_kept_soft_line_retains_native_justification` pins the policy that
truncation without ellipsis does not turn a kept soft line into a hard or final
line of the original paragraph.

The dependency adapter confines Parley 0.14's public but doc-hidden line-width
escape hatch. Upstream describes the separate alignment-width use while warning
that the escape hatch has not been carefully evaluated; the behavioral controls
pin the contract on which FLUI relies. This adds a line-break pass and makes no
performance improvement claim. The base direction is the paragraph's (decision 12).


### Image fitting preserves source texels and repeat placement

The image-region display command carries source texels separately from logical
destination and optional fitted repeat placement. Decoration and RenderImage
both paint through `ImagePlacement` (ADR-0229): `BoxFit::apply` on the
image's natural size plus alignment crops the source into the allocated box,
or a nine-slice records nine regions whose corners keep their logical size.
For decoration images, alignment may move the fitted source beyond
its decoded texels. The recorder intersects that source with the image bounds
and trims the destination proportionally, preserving scale and leaving the
unavailable part empty. Fully outside sources record no image; later commands
still paint. The engine family rows `decoration_cover_positive_overshoot`,
`decoration_cover_negative_overshoot`, `decoration_cover_vertical_overshoot` and
`decoration_cover_fully_outside` exercise the actual decoration producer.
Cover and the cropping FitWidth/FitHeight branches fill the allocation, so
repeating them adds no visible tile. They record the clipped image once.
For a mixed-axis None fit, trimming a cropped axis preserves the other axis's
fitted repeat period and phase. `decoration_cover_repeat_overshoot`,
`decoration_cover_repeat_x_overshoot`, `decoration_cover_repeat_y_overshoot` and
`decoration_none_crop_keeps_other_axis_repeat` pin these actual producer paths.
Fitted repeats preserve logical tile scale and aligned phase; legacy Canvas
repeat retains natural tile size and destination-origin phase. Color filters
and optional Paint survive dispatch. ADR-0115 specifies the command, instance
and replay contract; actual producer readbacks join the engine's existing
`painter::tests`.

### Decoding at a size

`Image::decode` (feature `decode`) decodes PNG, JPEG or GIF bytes into pixels at the
source's size, refusing a header whose size passes `MAX_DECODED_IMAGE_BYTES` before any pixel
decodes. `Image::decode_at(bytes, size_for)` decodes in full under the same limits and keeps the
size `size_for` answers for the source's size, each axis in `1..=source`: it reduces through
`fast_image_resize`, in premultiplied alpha where the source has an alpha channel, with a box
filter where both axes keep half or less and a triangle filter where either keeps more, where a
box drops whole source columns (ADR-0422 §7). It answers a `DecodedImage`: the pixels beside
the source's size, which layout reads, so a reduced decode lays out as the full one.

An Exif orientation, a JPEG's or that of a PNG's `eXIf` chunk before its pixels, turns the kept
pixels the way the image is to be shown (`paint/image_orientation.rs`), a gain map with them
(`a_gain_map_turns_with_its_base`); the size `size_for` gets and the source's size are the shown
one's (`each_orientation_shows_its_pixels_in_place`,
`a_turned_image_reduces_to_the_size_it_is_shown_at`). A model's texture stays as it is stored,
where its texture coordinates address it (`a_models_texture_stays_as_it_is_stored`).

A PNG decodes through `png` (`paint/image_png.rs`), which hands over its `cICP` code points; its
`iCCP` profile is inflated here, bounded at 1 MiB as it inflates. A JPEG decodes through
`zune-jpeg` straight into RGBA (`paint/image_jpeg.rs`), which hands over its APP2 profile; a file
cut short keeps an opaque grey where its rows are missing (`a_jpeg_cut_short_stays_opaque`). GIF
decodes through `image`, and so does a JPEG of four components, since `zune-jpeg` 0.5 writes those
into RGBA rows at the RGB stride. The `cICP` chunk names the colour first, then the
profile's own `cicp` tag, read with the matrix and range it states, then the profile's curves. PQ
and HLG over full-range RGB decode scene-referred (`paint/image_hdr.rs`, ADR-0477 §1): linear
light over 203-nit white, the HLG OOTF applied on the scene luminance for a 1000-nit peak, stored
as `Rgba16Float` with `ImageRange::Hdr`. A JPEG's gain map, the second image of its Multi-Picture
Format index with ISO 21496-1 or Ultra HDR XMP metadata, is checked offset by offset, decoded into
what its base leaves of `MAX_DECODED_IMAGE_BYTES`, reduced by the base's factor and kept as
`ImageRange::GainMapped` (`paint/image_gain_map.rs`); a map refused for any reason, a panic in its
decode included, keeps the base SDR and logs `image_gain_map_refused`. `Image::range` carries the
range, `Image::held_bytes` counts the map with the base, and the display list's fingerprint reads
both. Another profile converts with `moxcms` into the
working encoding, extended-range sRGB (`paint/image_profile.rs`, ADR-0470 §3): into linear sRGB
with extended range, then through the mirrored sRGB transfer, since `moxcms`' own extended curve
continues the linear segment below zero. A profile that takes sRGB ramps and secondaries to
themselves within half a code step converts nothing. The result stays RGBA8 where every channel
lands within `1/510` of `0.0..=1.0`, and is otherwise written again as `Rgba16Float`, which
`MAX_DECODED_IMAGE_BYTES` bounds at eight bytes a pixel before it is allocated. A 16-bit source
converts from its own depth, reduced at that depth when it is reduced. A
grey profile converts the grey, which `moxcms` reads only as grey channels. A profile over 1 MiB, or one `moxcms`
refuses, decodes as sRGB and logs `image_profile_refused` at `warn` on `flui.painting`
(`an_icc_tagged_png_converts_at_decode`, `a_refused_profile_decodes_as_srgb`,
`a_float_image_is_bounded_at_its_stored_depth`, `a_reduced_icc_tagged_png_converts_at_its_size`,
`a_grey_profile_converts_at_decode`).

Every conversion runs in blocks of 256 pixels, a plane a channel, and calls no power function a
pixel (`paint/image_channels.rs`). A matrix or grey profile over a large enough image, and PQ, read
each channel's light from a table over the source's codes and mix the three by a matrix; HLG reads
its scene light so and applies its OOTF to it. A profile's tables are read off `moxcms`' own
transform, one ramp a channel, and used only where they answer a lattice of colours as that transform
does within `1e-5` of light: a profile with a table over the three channels keeps the transform,
block by block (`a_large_tagged_image_converts_as_a_small_one`). The sRGB byte of a light is a look
and a comparison, the byte that rounding the transfer gives (`a_byte_is_the_encoding_rounded`); its
float is a line per 1/128 of an octave, within `1e-5` of the transfer
(`a_curve_follows_the_encoding`).

`ImageRequest` (`paint/image_request.rs`) is the size a caller asks a decode to keep: `full()`,
or a `Send + Sync` function of the source's size, whose answer `decode_size` clamps.
`decode_step` rounds the size a source is drawn at up to the smallest step `source × 2^(-k/4)`
at least as large. `ImageRequest`, `DecodedImage` and `decode_step` build without the `decode`
feature, since `flui-widgets`' image providers name them with or without it.

### Radial decoration carries both defining circles

Radial decoration resolves the focal alignment and initial radius along with
the outer circle. Ordinary and advanced engine consumers solve both circles
and honor tiling under ADR-0116. Shader masks admit any gradient that meets
the fill gradient rule. The engine's existing layer-effect readback
family includes the actual decoration producer and ordinary/advanced consumers.

### 24. Path length, trim, transform and lerp measure what a stroke draws

`Path::length` sums every segment a stroke traces, a closed contour's closing
line included, with curves measured to the construction tolerance. `trim`
takes fractions of that length: both are clamped to `[0, 1]`, `start > end`
wraps through the path's start (the window an animated offset moves past the
end of a closed shape), and each covered contour piece becomes its own contour.
A closed contour covered whole by one piece keeps its `Close`, so a stroke joins
the seam; a partial piece stays open. Degenerate inputs (equal or non-finite fractions, a path of no length)
give an empty path, never NaN geometry. `transform` applies a matrix's 2D
affine part and refuses perspective and non-finite matrices with `None`,
because projecting a curve's control points does not project the curve. `lerp`
morphs only compatible paths (same fill type, same element kinds), with exact
ends computed as `a·(1−t) + b·t`, and refuses non-finite results. The scenarios of
`tests/path_geometry.rs` pin each boundary.

### 25. Rounded polygons run one way, and their morph matches corners by arc length

`RoundedPolygon` rounds each corner with a circular arc, optionally flanked by
smoothing curves; when two corners need more of an edge than it has, both shrink
in proportion, arcs before smoothing. Every outline runs in the positive angular
direction whatever the input order, so convexity belongs to the outline and two
polygons always morph without turning inside out. Constructors are fallible
(`ShapeError`): fewer than three vertices, non-finite or duplicate neighbouring
vertices, zero area, out-of-range rounding, and any intermediate overflow.
Lengths, areas and directions are measured scale-free and curves are split by
weighted de Casteljau, so a polygon whose perimeter or area overflows although
its coordinates and extent are finite is still accepted, and still morphs.
`bounds` (and `normalized`, which fits it to the unit square) covers the corner
and edge curves taken whole, before the drawn outline splits the first arc to
start in its middle, so a regular shape's box is as symmetric as the shape.
`Morph` matches corners of the same convexity nearest first without crossings,
cuts both outlines at the union of their arc-length breakpoints, and
interpolates through `Path::lerp`, inheriting its domain. The algorithm and the
`material_shapes` parameters are checked against androidx.graphics.shapes and
Material's shapes at the revisions named in `shapes_contract`; the code is not a
port. The rows of `shapes_contract` pin each boundary.

### 26. A border paints the widths it was resolved to at the device pixel ratio

An authored `Border` has no paint and no insets (ADR-0425 §5). `Border::resolve(ratio)` gives a
`ResolvedBorder` (`styling/resolved_border.rs`) whose each painting side is
`resolve_stroke_width` of its width, a whole number of device pixels; a side that is missing,
hidden, not positive or not finite paints nothing and insets nothing, and a solid side whose
width is not finite makes the painters refuse the border as the canvas refuses any draw whose
geometry is not finite. `BoxDecoration::paint` and `TableBorder::paint` take the
`DevicePixelRatio` and resolve once, so the inset shadow's padding edge and the band are one
width, and a render object that resolved the same border in layout (`RenderContainer`) lays its
child out at `ResolvedBorder::insets`.

`BorderSide::stroke_align` is the share of a side's width outside the box: 0 inside it, 1 around it.
It resolves with the width, to a whole number of device pixels on each side of the edge, and of an
odd width centred on the edge the extra pixel lies inside. The insets are the part inside, an inset
shadow is cast from it, and `BoxDecoration::ink_bounds` counts the part outside. Each band's inner
edge is its outer edge moved by the resolved width, so the engine, which fits both edges, draws them
that many pixels apart at any fractional offset.

A uniform border is one ring; a border whose painting sides share one colour, under a radius, is one
ring too, its two shapes the box's moved per side with each round corner grown or
shrunk by the sides beside it (`ResolvedBorder::outer_edge`, `inner_edge`), as Flutter's
`paintNonUniformBorder` does. Sides of different colours under a radius, or that meet in a corner,
and the sides of a circle's border that differ at all, are one `DrawOp::Border`, whose `BorderBand`
holds the outer edge, the widths and the four colours (ADR-0561). A circle's band is not on the
grid: the engine draws a circle where it stands (ADR-0425 §4), so a fitted band would leave its fill
off centre. Any other border is a rectangle for each side. A table's interior lines are lines parallel to an axis with butt caps at the
resolved width, which the engine fits like a rectangle; a stroked path is never fitted.
`a_one_logical_pixel_border_is_one_device_pixel` and
`a_divider_and_a_line_of_one_logical_pixel_are_whole_device_pixels`
(`crates/flui-engine/src/tests/stroke_width_readback.rs`) read each band back at ratios 1.25, 1.5,
1.75 and 2.0 and four device origins.

A border with a side of dashes or dots is laid by `styling/broken_border.rs` as strokes along the middle of its band,
its pattern fitted so that corners are whole and a ring has no seam
([ADR-0629](../../docs/adr/ADR-0629-the-dashes-of-a-border-are-fitted-to-its-sides-and-a-gradient-is-of-the-whole-border.md)).
`BoxDecoration::border_gradient` is laid over the box and drawn in the same band. Insets and `ink_bounds` read widths
alone.

### 27. A box shadow is one op with the authored offset, blur and colour

`BoxDecoration::paint` records each `BoxShadow` whose silhouette has an area as one op, a
`DrawOp::BoxShadow` in every case but one: a silhouette, the side of it the shadow falls on
(`BoxShadowSide::Outer`, or `Inset` with the spread its hole is drawn in by and the
`EdgePlacement` of the fill it is cut with: `AsRecorded` for a circle without a gradient,
`DeviceGrid` for the rest), the offset, a
`BlurSigma` and the colour. The one is the outer shadow of a `BoxShape::Circle` without a blur,
which is a `DrawOp::Circle`: a sharp box shadow is a rounded fill, whose edges the engine fits to
the device grid, and a circle is drawn where it stands (ADR-0425 §4), so the shadow and the circle
over it keep one centre. A circle's image is clipped to the circle's path for the same reason, a
rounded box's to the rounded rectangle its fill is drawn as, and `RawMagnifier` cuts its glass out of
its shadows by the path.

No value of the op is derived from an elevation: `DrawOp::Shadow`, whose sigma, downward shift and
alpha are a function of its elevation, is what `PhysicalModel` and `Material` cast (ADR-0428), and
a box shadow at zero offset is centred on its box at its full alpha. `BlurSigma::from_blur_radius`
is the one conversion of a blur radius (ADR-0309 §4), for text and boxes: Flutter's and Skia's,
wider than CSS's half of the radius. A radius of zero is a hard edge.

The silhouette of an outer shadow is the box's shape moved out by the spread, each corner the
outset-adjusted border radius of CSS Backgrounds 3
(`w3c/csswg-drafts@59cadb25386f css-backgrounds-3/Overview.bs:2510-2518`, for a shadow `:3618`;
`styling/box_shadow_paint.rs`). With `coverage` twice the smaller of `rx / width` and
`ry / height`, a radius `r` of at most the spread grows by
`spread · (1 − (1 − r / spread)³ · (1 − coverage³))`; a wider one, or any corner of a coverage past
one, grows by the spread. A square corner stays square, and a round box, whose coverage is one,
casts the circle a `BoxShape::Circle` of its size casts. The recommendation's older curve has no
coverage and flattens that circle. `RRect::inflate` gives a square corner a radius of the spread,
the shape every point of which is that far from the box; it is not used here.

The whole silhouette is drawn, the part under the box included: a shadow with only a spread shows as
a ring around an opaque box, and a transparent or translucent one shows it through. That is
Flutter's rule and the one `BoxShadow` documents, where CSS cuts the border box out. An inset shadow
is cut to the padding box.

The box's radii are fitted to its rectangle once (`fitted_rrect`), and the border's inner edge, the
padding box and the shadow's silhouette are derived from the fitted radii. Fitted apart, a radius
wider than the box gives the outer and the inner edge different scales, and the ring between them
changes width along the corner. The border's hole and the inset shadow are recorded with one inner
edge, with the corners the border leaves: a radius of 40 on a height of 40 leaves 38 in a hole 36
high under a border of 2, and the hole is its box cut by that arc. Scaled to 36, the arc would leave
the border 1.2 wide at the corner's middle
(`a_border_keeps_its_width_in_a_corner_as_tall_as_its_box` and
`an_inset_shadow_follows_a_corner_longer_than_its_side`,
`crates/flui-engine/src/tests/cut_corner_readback.rs`).

`an_outer_shadow_keeps_its_offset_blur_and_color`,
`a_shadow_spread_shapes_its_corners_by_the_css_curve`,
`overlapping_radii_are_fitted_once_for_every_edge`, `a_circle_cuts_its_image_where_it_stands` and
`a_box_shadow_extent_is_its_moved_silhouette_and_its_blur` hold the recording. The pixels are held
by `a_box_shadow_is_the_convolution_of_its_silhouette`,
`a_box_shadow_without_blur_is_a_solid_shape` and `a_circle_keeps_one_centre_with_its_ring`
(`crates/flui-engine/src/tests/shape_shadow_readback.rs`).

### 28. A line mesh is points, and its width belongs to the draw

`Canvas::draw_line_mesh` draws a `LineMesh`, polylines a builder collected on any thread, in one `LineWidth` and one
colour ([ADR-0621](../../docs/adr/ADR-0621-lines-made-ahead-lie-on-the-gpu-as-points-and-their-width-is-a-number-of-the-draw.md)).
The mesh is an `Arc`, equal to its clones alone, so a recording that holds it is compared by address and the
engine keeps its points on the GPU by the same address. What a stroked `Path` can do and a mesh can not
(dashes of any list and phase, miters, square ends, shaders, blend modes) stays with the path; the mesh is for many
segments that hold still while their width, colour or transform changes.

A `LineStroke` is the width with a `LinePattern` along the line, dashes or arrows
([ADR-0630](../../docs/adr/ADR-0630-a-dash-and-an-arrow-are-a-pattern-that-the-gpu-lays-along-a-line-by-its-length.md)). It is of the draw too,
in widths of the line, and a line holds a whole number of patterns. `LineMesh::lengths` measures the points at the first
draw that has a pattern.

A width of the screen reaches a number of device pixels past the points, which no box of the canvas says:
`DisplayList::damage_extent` answers without it and `DisplayList::physical_reach` says how many pixels to add
once that extent is mapped. A reader that maps nothing takes `DisplayList::extent_at_any_scale`.

### 29. An area is cut where it is made

`Canvas::draw_area_mesh` fills the areas of an `AreaMesh` with one colour
([ADR-0623](../../docs/adr/ADR-0623-an-area-is-cut-into-triangles-where-it-is-made-and-its-outline-smooths-its-edge.md)).
Its builder cuts each area into triangles as it is added, on whatever thread that is, in a number of steps that is
bounded: one that takes more is refused by a typed error and the others stay. The mesh is its outline, a `LineMesh`,
with the triangles between the points of it. A colour one sees through is recorded as a `save_layer` around the
opaque draw, so areas that meet are blended once.

What a filled `Path` can do and a mesh can not (curves, the two fill rules, shaders, blend modes, an edge that is
smooth to both sides) stays with the path; the mesh is for thousands of areas that hold still while their colour or
transform changes.

### 30. A word goes along a line, and over a halo, as a paragraph

`ShapedParagraph::along` and `ShapedParagraph::halo` answer paragraphs
([ADR-0626](../../docs/adr/ADR-0626-a-word-goes-along-a-line-and-under-a-halo-as-the-paragraph-it-is.md)):
the first turns each glyph with the line under its letter (`ShapedRun::turns`), the second writes its width into
the `Synthesis` of every run, so a halo is a glyph image of its own. Neither is a draw operation, so what reads a
paragraph from a display list reads these. The boxes of lines, letters and columns are not kept along a line: it
is asked for its ink alone. `TextPainter::shaped` is the paragraph to begin with.

A halo is made from the distance to the outline on both routes, the mask and the field. A stroke of the outline is
not used: where a counter is smaller than the halo its two sides wind against each other and leave a hole.
