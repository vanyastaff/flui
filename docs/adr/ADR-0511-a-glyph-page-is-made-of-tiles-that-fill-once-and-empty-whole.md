# ADR-0511: A glyph page is made of tiles that fill once and empty whole

- **Status:** Implemented (2026-12-24)
- **Date:** 2026-12-24
- **Supersedes:**
  [ADR-0480](ADR-0480-a-full-glyph-page-grows-before-it-evicts-and-evicts-only-at-the-device-limit.md)
  (the whole record: its order "grow before evicting" stays the rule, stated here in §2),
  [ADR-0461](ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md)
  §1 for the pinned class of the glyph pages, and §3 for the eviction and the generations of glyphs
  and for the epoch a new font source advances only,
  [ADR-0463](ADR-0463-a-layer-that-fails-to-record-is-left-out-of-its-frame-and-the-walk-restores-the-state-it-entered-with.md) §1 for what a rewound scope
  releases in the glyph atlas only,
  [ADR-0464](ADR-0464-a-retained-frame-draws-into-its-retained-image-in-place-inside-its-one-submission.md)
  "Consequences", the clause that the frame path keeps one submission, for a submission that writes no
  window's image only,
  [ADR-0067](ADR-0067-engine-owned-glyph-atlas.md) for how a page is packed and the CPU copy it keeps
  only,
  [ADR-0108](ADR-0108-plugin-scene-render-callback-safety.md) "Decision", the clause that
  a change of source replaces the text atlas only,
  [ADR-0304](ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md) §9 and
  [ADR-0305](ADR-0305-one-gpu-context-serves-every-surface-through-a-raster-executor.md) §1 for the
  recording epoch a new glyph atlas advances only
- **Related:**
  [ADR-0305](ADR-0305-one-gpu-context-serves-every-surface-through-a-raster-executor.md) §1 (one atlas
  serves every window),
  [ADR-0430](ADR-0430-a-glyph-is-a-hinted-mask-on-the-resting-device-grid-and-a-canonical-distance-field-under-motion.md)
  (which bitmap a glyph asks for),
  [ADR-0510](ADR-0510-the-runs-of-a-segment-have-one-order-and-every-pass-draws-in-it.md) (one run of
  glyphs draws the text of many chunks)
- **Sources:** `google/skia@c496445d src/gpu/graphite/DrawAtlas.cpp` (plots; `compact`, lines 330 to
  473); `zed-industries/gpui@c267f389b crates/gpui/src/scene.rs:874` (a batch a texture) and
  `crates/gpui_renderer_wgpu/src/wgpu_atlas.rs:373` (a texture goes with its last tile);
  [bugzilla 1544050](https://bugzilla.mozilla.org/show_bug.cgi?id=1544050) (WebRender leaves texture
  arrays); [etagere's notes](https://nical.github.io/posts/etagere.html) (shelves fragment in a long
  session); M. Rosenblum and J. Ousterhout, "The Design and Implementation of a Log-Structured File
  System", 1992, §3 (segments are cleaned whole, by how little of them is live and how old it is)

## Context and problem statement

`GlyphAtlas` (`crates/flui-engine/src/resources/glyph_atlas.rs`) kept every glyph bitmap of a context
on two square pages, `R8Unorm` masks and `Rgba8Unorm` colour glyphs and distance fields. A shelf
packer filled a page, a full page doubled its side up to 4096 texels, and at that size it evicted
glyph by glyph (ADR-0480). A CPU copy of the whole page carried the texels from one size to the next.

What was measured, with the glyphs of two faces at UI sizes and with squares of CJK sizes, each glyph
with a clear border of its own:

| | Shelves of a page, by its side (512, 1024, 2048, 4096) | One skyline of 512 by 512 |
|---|---|---|
| Latin and Cyrillic, 16 sizes of 11 to 64 pixels | 60%, 51%, 53%, 28% | 72% |
| the same, 8 sizes of a 2x display | 62%, 65%, 63%, 59% | 74% |
| CJK of 16 pixels | 53%, 55%, 57%, 57% | 69% |
| CJK of 32 pixels | 55%, 60%, 62%, 64% | 75% |
| colour glyphs of 18 to 64 pixels | 58%, 62%, 61%, 65% | 82% |

The share is of the page's texels under a glyph's own bitmap when the page has no room left. What
followed from that design:

- A page never got smaller while its text was on the screen: the ledger could only free it whole, and
  only in a draw that used none of its glyphs. Both pages at their limit were 160 MiB, half of it the
  CPU copies.
- At the limit a glyph could be dropped after every older glyph was evicted, since the freed shelves
  kept their heights.
- Each kept recording listed every glyph it drew, 24 bytes each, and at the limit looked at each of
  them in every frame.
- A frame of a development plugin's window next to an ordinary one threw the atlas away twice.

How does the atlas hold the text on the screen, and little more, at a cost of the frame that does not
grow with the glyphs it holds?

## Decision drivers

- A glyph an instance of the open frame names keeps its texels until the frame is submitted.
- Room is made without a second rasterization of what is on the screen, where it can be.
- A window that shows a still page draws nothing, so nothing says that its glyphs are in use.
- A warm frame does work for each recording and each glyph run it draws, never for each glyph held.
- The text of many chunks is one draw (ADR-0510).
- Every backend the engine draws on, WebGL2 included, and no new branch in a glyph's fragment.

## Considered options

1. Shelves and glyph by glyph eviction, as before.
2. Shelves, and a copying collection between frames: a new page, with every glyph drawn lately copied
   to it.
3. Textures of one size, each bound for the glyphs on it, so a run of text ends where the texture
   changes (GPUI).
4. The same textures, up to four bound together, and the shader picks one by the glyph's page (Skia).
5. Tiles on one texture that grows and shrinks, moved whole by copies on the GPU.
6. Tiles on the layers of a texture array.
7. Option 5, with instances that name a tile and a place in it, and a table of the tiles' origins that
   the vertex shader reads, so a move changes no recording.
8. No atlas: outlines or strips of coverage in a buffer, evaluated in the fragment shader.

## Decision

Chosen option: 5, because a tile is the unit in which text comes and goes: what a tile frees is one
rectangle, what a recording has to check is one number a tile, and what a resize has to move is one
copy a tile, while a run of text goes on drawing from one texture.

### §1. A page is a grid of cells, and a tile fills once

A page is one texture, a grid of square cells of 512 texels, or a quarter of the device's limit where
that is less, as many of them as the limit holds whole. A `Tile` covers one cell. It is filled by a
skyline: a glyph goes where its top ends lowest, and no room inside a tile is given back on its own. A
glyph has a clear texel of its own on each side, and a tile one more along its edges, so a turned
glyph, whose samples reach the second texel out, reads nothing a tile before or beside it left. A page
has one open tile, the only one new glyphs go to. A glyph too large for a cell gets a tile of its own
that covers a block of cells and is closed at once.

A tile keeps its texels on the CPU while it is open, and after that until they are sent. So the CPU
holds one tile a page between frames, and in the frame that fills tiles as many as it filled.

A glyph is stored by its tile and its place in it, and the tile knows its cell, so a tile moves
without a visit to its glyphs. A page with no tile has no texture, and the bind group names a clear
texel in its place: an application without colour glyphs or large text pays nothing for them.

### §2. The order room is made in

1. the open tile;
2. a free cell, or a free block for a large glyph, which opens a new tile;
3. a page of twice the cells, wider and taller in turn, up to 4096 texels or the device's limit; every
   tile keeps its cell;
4. at the limit, the cells whose tiles were drawn from longest ago, none of them in the open frame;
   for a block, the place whose most recent tile is the oldest;
5. nowhere: the glyph is dropped for this frame, and what was recorded without it is not kept.

A tile keeps two stamps: the atlas frame that last drew from it, which holds it in place while that
frame is open, and the ledger's draw tick, which is its age. A rewound `ChunkScope` gives back the
frame stamps only it made.

Text on the screen can be spread thinly over every tile of a full page, a few glyphs on each, and then
step 4 finds nothing in the middle of a frame. So the end of a frame leaves a page at its limit an
eighth of its cells for the next one to take: those that are free or that this draw did not read. Where
fewer are left it cleans, as a log-structured file system cleans the segments with the least live data:
the tiles this draw read least go, and what it read of them is packed anew by the next frame. A tile
the draw did not read is left to step 4, since it costs nothing where it lies.

Cleaning regains only what is not read, so three things bound it:

- a tile that one of the last 120 draws read whole, or a quarter of a cell of, stays; the draw that
  opened a tile counts as one that read it whole;
- the run of tiles that goes is the shortest that leaves the eighth, or the most cells there are to
  gain, counting that the glyphs read on them take a cell for each half a cell of texels;
- where that gains no cell, nothing goes.

So text at rest comes to rest on the page: what was packed anew lies on tiles the draw reads whole, and
those are not cleaned again. The look back is for windows that draw in turn and share glyphs: each reads
a little of the tiles the other reads whole, and without it each would throw out the other's text on
every draw. It also bounds what any order of draws can cost: a tile is packed anew for room kept for
later at most once in 120 draws. What a draw read of a tile is counted in texels, each glyph once a
recording, so glyphs that many recordings share count more than once and the count errs towards keeping
a tile, even where a glyph is left out for want of it
([gaps](../gaps.md#a-glyph-page-at-its-limit-can-leave-a-glyph-out)).

A frame that drops glyphs for want of room asks for more: room for them beside the eighth, and tiles
this draw read up to half a cell, whatever another draw read. A glyph of several cells also needs them
side by side. The place whose tiles the draw read least of is cleared for it, none that another large
glyph of the last 120 draws lies on, since two windows would take it from each other for ever, and only
where the frame leaves as many cells free or unread as it takes: what lay there may need as many cells
as it had. A new tile of one cell takes those cells last, for the next 120 draws: the text may have let
the glyph go. Every frame that drops one looks for the place, of the largest size dropped first; but
where cleaning did not make enough room for one, the page cleans for another as large 120 draws later
at the earliest. Text that needs more than a whole page finds nothing to regain: it leaves the same
glyphs out of each frame, rasterizes each of them once a frame, and lets no other glyph go.

The cells a cleaning left are as good as read by its draw, so the page does not get smaller by them
before the next frame has come. The window whose frame dropped a glyph owes a full repaint if room was
made, so its next frame has the glyph. A window at rest draws no next frame, so its slot asks the owner
for one, which draws the scene the window shows again. A scene asks once, until a draw of it owes
nothing: it left no glyph out, or no room can be made for what it left out. Where two windows take each
other's tiles on every draw, neither draws for as long as the other does. While a track of the scene
moves (ADR-0439 §3) its next tick is that draw, and only the tick that shows the tracks at rest asks.

### §3. A resize is a copy on the GPU

Growing, shrinking and placing change the atlas's records. `GlyphAtlas::send` brings the textures to
them: where a page's size changed it makes the new texture, copies each tile that has texels on the
old one from the cell it was in to the cell it is in, and submits those copies; then it writes the
texels new since the last call, wherever their tiles are now. A page that grew several times in one
frame is copied once. A frame sends before its passes are encoded. A shrink is decided and sent between
frames, by the memory pass or by the host's notice, before that call returns, since no frame may follow
it; the budget held at a chunk's boundary leaves the textures to the frame.

The copies are a submission of their own through the device domain. wgpu runs a texture write ahead of
the command buffers of the submission it goes with, so in the frame's own encoder a write of a later
flush could be overwritten by a copy of an earlier one, and a frame that fails before its submission
would take the copies with it. The rule that a frame makes one submission (ADR-0464) holds the window's
retained image to its verdict; a submission that writes no window's image leaves that untouched.

A refused submission (the domain's backlog, or a lost device) empties the atlas. In a frame it fails
that frame with the domain's error, and a fault the device reports there fails it as any other object's
does: the slot protocol drops the painter with its atlas. Between frames a fault empties the atlas too,
and the next frame rasterizes what it draws. On the web a fault of a shrink is reported late, so there
it reaches the next frame that reads the page.

### §4. A recording names tiles

A tile carries a `Generation`, new when it opens and when it moves. A recording holds the tiles its
glyphs are on, each with its generation and the texels it reads there (`GlyphPlacements`). A splice
compares one generation a tile and marks the tile drawn. A tile evicted or moved is a miss, and the
recording is made again, from glyphs that are still placed where the tile only moved.

### §5. The pages give memory back

The pages are of the ledger's cache class whole; nothing of them is pinned. A page releases bytes only
by getting smaller: to half its cells, a quarter and so on, or to no texture once it has no tile. A
shrink is planned first (which tiles go, where each of the others lies) and done only when the plan
fits: every tile drawn from at or after the ledger's bound stays, the most recent of the others with
them, and an eighth of the smaller grid's cells, one at least, is free after it, so that the next new
glyph does not double the page again. A tile that lies inside the smaller grid keeps its cell.

The age a page answers the ledger is the age of the most recent tile that would have to go for it to
halve, and the first tick where none would. A page in use by the frame being recorded never gets
smaller, so a budget held in the middle of a frame moves no glyph an instance names. A frame's budget
takes no tile drawn from in the last 120 draws, the age of the transient class
(`MemoryHolder::spares`): two windows that draw in turn over the budget would otherwise rasterize each
other's text on every draw. A `Moderate` notice of the host may take every tile but those of the last draw,
and `Critical` leaves no tile, no texture and no texels on the CPU.

A page also shrinks with no budget to press it, once the tiles that would have to go were not drawn
from in 3600 draws: a minute of an animation at 60 Hz. The cost is one rasterization of the text of a
window, or of a part of a window, that stood still for that minute beside something moving. An
application that stops drawing at its fullest moment keeps the pages until it draws or its host asks
for memory.

### §6. Each source of fonts has its own keys on the same pages

Font blob ids are local to the image that shapes a scene, so the scenes of a development plugin and
the ordinary ones may give one id to two faces. The atlas keeps a rasterizer and a table of glyphs for
each `FontSource`, and the tiles hold glyphs of both. Selecting a source changes which table answers.
Resetting a source's fonts drops its rasterizer and its table; its texels stay unread on their tiles
until those go. A tile that goes takes from the tables only the entries that still name it, so a key
placed again after a reset keeps its new place. The recording cache keeps an epoch for each source, so
windows of two sources that draw in turn replay what each recorded.

### Consequences

- Good, because at the limit an eviction makes one clean rectangle.
- Good, because between frames the CPU keeps one tile a page, 256 KiB of masks and 1 MiB of colour, in
  place of a copy of every page, and a page that grows sends nothing over the bus again.
- Good, because a splice of a kept recording costs a comparison a tile, at the limit as below it.
- Good, because the font sources share the pages without a reset.
- Bad, because an eviction takes the glyphs of a tile that are in use with those that are not: up to
  a few hundred small ones are rasterized again as they are drawn.
- Bad, because a page that shrinks moves tiles, and a recording over a moved tile is made again once.
- Bad, because a draw that opens the colour page takes 1 MiB where it took 256 KiB, and a tile keeps
  the texels of glyphs nobody draws until it goes.
- Bad, because a glyph dropped for room comes a frame late, and that frame draws the whole scene again;
  where it leaves the glyph out too, the window shows its text without it until something in it changes
  ([gaps](../gaps.md#a-glyph-page-at-its-limit-can-leave-a-glyph-out)).
- Neutral, because a resize takes a submission of its own: six from the first cell to the largest page.

### Confirmation

- The records of a page have no device in them, and the tests of `resources/glyph_atlas/tiles.rs` hold
  §1, §2 and §5 on them: under random glyphs, frames, resizes and evictions no two glyphs meet, no tile
  of the open frame goes or moves, and a page gets smaller or lets nothing go
  (`a_tile_the_open_frame_read_stays_and_no_glyphs_meet`); a thinly read page at its limit drops nothing;
  windows that share glyphs keep them on a full page, though one of them also has a glyph too large for
  any place; and a place is made for a large glyph only where the text needs none of it back.
- `the_texture_holds_each_glyph_where_its_slot_is` reads both pages back after every step of a random
  run: each glyph lies where its slot is, with two clear texels around it, whatever grew, went or moved.
  `painter/tests/glyph_page_growth.rs` compares frames: a page that grows in the next frame and in a
  later flush of one frame, and one that shrinks with no frame after it, its copies taken or faulted.
- `resources/glyph_atlas/tests.rs`: a page that grows sends no texel twice; text larger than a page
  leaves the same glyphs out of every frame, alone and beside another window; text at rest on a full
  page is not packed anew; glyphs that fit only between the others are drawn a frame later, a large one
  too; two windows that draw in turn over the budget rasterize each glyph once; a page nobody reads
  gives its memory back; and a refused submission leaves an atlas that draws the next frame.
- `gpu_context/shared_glyph_atlas_tests.rs` counts on window slots: two windows, an idle one and a lent
  scene rasterize each glyph once and keep their recordings, and a window that dropped glyphs draws its
  next frame in full.
- The request for the frame is held at each step it takes, on scripted draws:
  `a_scene_that_left_glyphs_out_asks_for_one_frame_until_a_draw_leaves_none_out` and
  `glyphs_left_out_of_a_moving_scene_ask_for_a_frame_once_it_rests` in the executor,
  `a_redraw_of_the_held_scene_publishes_the_same_version_over_the_whole_window` in the UI runtime, and
  `a_window_whose_frame_left_glyphs_out_draws_its_scene_once_more` in the application's host, inline and
  on a raster thread.

## Pros and cons of the options

### 1. Shelves and glyph by glyph eviction

- Good, because the glyph used last is always the last to go.
- Bad, because of what the context lists.

### 2. Shelves and a copying collection

- Good, because it packs what is in use more tightly than anything else here.
- Bad, because every glyph moves, so every kept recording is made again, and a copy a glyph is
  thousands of commands.
- Bad, because the glyphs in use have to be known, so each recording still lists all of its own.

### 3. A texture for each batch

- Good, because nothing is copied or moved, no shader changes, and a texture that empties goes at once.
- Bad, because the text on the screen comes from as many textures as the session spread it over, and
  each of them ends the run: the labels of a list, one draw since ADR-0510, become a draw a texture, on
  every frame, for a resize that comes a few times in a session.
- Bad, because a texture goes only with its last glyph, and one glyph in use holds all of it. Skia's
  plots exist to free less than a texture.

### 4. Up to four bound textures

- Good, because the runs stay whole and nothing is copied.
- Bad, because each fragment of text branches over four textures on every frame.
- Bad, because a page starts at its full size, or grows by a copy as in option 5.

### 6. Tiles on the layers of an array

- Good, because a page is a layer, and the shader reads it with an index.
- Bad, because an array grows only by a copy of all of it, and WebRender left arrays for the defects
  of drivers in blits between layers and in uploads to them.

### 7. A table of the tiles' origins

- Good, because a move is seen by nobody.
- Bad, because each vertex of text reads the table on every frame, to save one recording of the
  visible text each time a page shrinks.

### 8. No atlas

- Good, because it holds no texels and any size is sharp.
- Bad, because the fragment pays for the outline on every frame, and small text loses its hinted
  masks (ADR-0430). It is a route for large text, not a replacement of the atlas.

## More information

The copies could also lead the frame's own submission, in a command buffer before its passes. Then the
writes of later flushes have to go to the texture a copy reads until that submission is made, a frame
that fails has to give the old texture back, and a shrink between frames needs a submission of its own
all the same.

Skia opens a page of 2048 by 2048 whole, with plots of 512 by 512 or 256 by 256, and keeps the CPU
copy of each plot. Its `compact` ages the plots only over flushes that used the atlas, evicts those of
the last page that few flushes used while an earlier page has an idle plot, and drops the last page
when it is empty; it does not move a plot. A page here is one texture, so the step that lets it shrink
is the move.

To be revisited if a device shows text whose glyphs in one frame do not fit 4096 by 4096 texels: then a
second texture for the overflow (option 3) is the next step.
