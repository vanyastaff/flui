# ADR-0416: Text shapes per UI runtime over Parley and crosses the display list as neutral runs

- **Status:** Implemented (2026-12-08)
- **Date:** 2026-12-08
- **Supersedes:** [ADR-0092](ADR-0092-per-realm-text-over-parley.md) whole: this record states the
  whole current rule for shaping, font collections, shaped runs, glyph keys and host fonts, and
  with it the ADR-0092 clauses that ten records replaced, each in the section named here:
  [ADR-0114](ADR-0114-paragraph-allocation-line-alignment.md) (lines align inside the allocated
  box, §1), [ADR-0122](ADR-0122-validated-glyph-image.md) (`GlyphImage` admission, §5),
  [ADR-0183](ADR-0183-explicit-numeric-text-sizing.md) (raw queries and fallible text loans, §3),
  [ADR-0270](ADR-0270-the-emoji-generic-starts-with-the-platforms-colour-face.md) (the emoji
  generic, §7), [ADR-0271](ADR-0271-the-host-feed-asks-the-platform-which-faces-fall-back.md) (the
  host's fallback answer, §7), [ADR-0309](ADR-0309-every-text-paint-attribute-crosses-the-display-list.md)
  (a run carries its colour alone, §4), [ADR-0371](ADR-0371-before-the-first-release-no-xtask-gate-holds-a-rule-about-the-sources.md)
  (no `xtask globals` or `reach` gate, §2), [ADR-0397](ADR-0397-an-icon-face-is-in-a-binary-only-where-a-package-or-the-application-asks-for-it.md)
  (icon faces, §7), [ADR-0408](ADR-0408-a-lock-is-parking-lots-which-does-not-poison.md) (the host
  face cache's lock, §3) and [ADR-0413](ADR-0413-glyph-rasterization-over-skrifa-and-zeno.md)
  (`FontRasterizer` over `skrifa` and `zeno`, §5). Each of the ten stays in force for its other
  decisions, and its `Supersedes` line still names the ADR-0092 clause it replaced.
- **Superseded-by:** [ADR-0451](ADR-0451-a-host-face-joins-the-bundled-family-at-a-heavier-weight-it-lacks.md)
  for §7's host copy of the bundled family, at SemiBold and heavier;
  [ADR-0492](ADR-0492-a-long-text-is-laid-out-in-blocks-and-an-edit-lays-out-the-blocks-it-touches.md)
  for §1's rule that a buffer of several paragraphs is never one layout, which no code followed;
  [ADR-0491](ADR-0491-the-lines-of-a-paragraph-at-a-width-are-added-up-from-its-shaping-and-placed-when-something-reads-them.md)
  for §1's clause that one layout of Parley's answers a paragraph's size at every width;
  [ADR-0503](ADR-0503-a-text-that-does-not-fit-hides-a-range-of-its-line-and-an-ellipsis-stands-in-its-place.md)
  for §1's clause that the ellipsis is shaped into the last kept line;
  [ADR-0505](ADR-0505-a-glyph-is-looked-for-in-every-family-its-style-lists.md)
  for §7's "One family rule": every held family a style lists is walked, not one;
  [ADR-0509](ADR-0509-a-text-is-filled-with-a-colour-or-a-gradient-and-the-glyph-pipeline-draws-both.md)
  for §4's clause that a run carries a colour and no other paint attribute: it carries a fill
- **Superseded-by:** [ADR-0452](ADR-0452-a-paragraph-lays-out-the-boxes-its-spans-embed-and-an-editing-value-holds-its-placeholders.md) §9,
  for §6's clause that grapheme and word boundaries come from ICU4X's segmenters only: they are
  those segmenters with one tailoring, a U+FFFC being a segment of its own.
- **Superseded-by:** [ADR-0627](ADR-0627-the-words-of-a-script-without-spaces-are-told-by-dictionaries-a-feature-brings.md)
  §2 and §3, for §6 only (its last sentence: dictionaries are built with a feature, and Parley is given them)
- **Superseded-by:** [ADR-0565](ADR-0565-a-render-id-carries-its-owners-seal-above-its-count-and-resolves-in-no-other-owner.md) §3,
  for §3's "`PipelineOwner::new` and `new_with_capacity` take the handle" only: `try_new` and
  `try_new_with_capacity` take it, and the two named there exist in a testing build.
- **Superseded-by:** [ADR-0637](ADR-0637-a-label-in-a-style-set-before-has-its-letters-shaped-alone.md) for §1 only
  (that every paragraph has a builder of its own: a label in a style set before has none)
- **Related:** [ADR-0065](ADR-0065-painting-owns-shaping-text-crosses-the-display-list-shaped.md)
  (painting owns shaping; painted as measured), [ADR-0066](ADR-0066-display-list-command-representation.md)
  (the closed `DrawOp` vocabulary), [ADR-0067](ADR-0067-engine-owned-glyph-atlas.md) (the engine's
  glyph atlas), [ADR-0090](ADR-0090-ime-pull-text-store-contract.md) (the text store answers geometry
  from this layout), [ADR-0097](ADR-0097-no-process-global-state-gate.md) (no process-global
  state), [ADR-0108](ADR-0108-plugin-scene-render-callback-safety.md) (the plugin atlas's font
  source), [ADR-0266](ADR-0266-one-owner-thread-ui-runtimes-isolate.md) (one owner thread, isolated
  UI runtimes), [ADR-0305](ADR-0305-one-gpu-context-serves-every-surface-through-a-raster-executor.md)
  (the GPU context whose painter owns the atlas), [ADR-0310](ADR-0310-a-text-decoration-is-drawn-where-its-font-puts-it.md)
  (decorations), [ADR-0393](ADR-0393-a-development-reload-applies-one-of-three-tiers-chosen-from-the-shape-of-the-edit.md)
  §4 (a restart renews the collection)
- **Revised:** 2026-12-30: §3 and §7 name the faces an application registered, which end the order (ADR-0505). 2026-12-29: §7 lets the language of a text pick its Han list (ADR-0574). 2026-12-25: §1 names the text held without a layout (ADR-0533). 2026-12-23: §1 says where the size at another width comes from (ADR-0491), and that the shape cache
  finds a text by what shapes it, without its colours and its box; its largest entry is 36 KiB, with the table of
  where a paragraph's lines may end in it. 2027-01-01: Confirmation names the painting, rendering and runtime test modules and `#[test]` functions directly; 2027-01-01: the tests are named by the module that holds them.
- **Sources:** `linebender/parley@v0.13.0` (the version of the record) and
  `linebender/parley@v0.14.0 CHANGELOG.md`; fontique at `linebender/parley@v0.13.0
  fontique/src/collection/mod.rs:585-599` (`sync_shared`) and `linebender/parley@v0.13.0
  fontique/src/source_cache.rs:95-104` (`SourceCache::get`);
  `pop-os/cosmic-text` 0.19.0; `harfbuzz/harfrust` 0.16; `googlefonts/fontations` (`skrifa` 0.49)

## Context and problem statement

FLUI shapes text in `flui-painting` and draws it in `flui-engine`. The scope of this record is
`flui-painting`'s `parley_text`, `text_layout`, `glyphs` and `display_list::paragraph` modules,
`flui-rendering`'s text loans (`pipeline/text_context.rs`), `flui-runtime`'s per-UI-runtime text
service, `flui-app`'s font services (`app/runtime.rs`, `app/runner/fonts.rs`) and the engine's
glyph atlas.

ADR-0092 moved FLUI from one process-wide cosmic-text `FontSystem` behind a lock to Parley, with
one shared font collection, a text context per UI runtime and shaper-neutral runs on the display
list. It carried a ten-step migration, eight acceptance gates and the measurements that closed
them; every step has landed and cosmic-text is gone. Ten later records then each replaced one
clause of it, so a reader had to apply ten patches to learn the rule. This record supersedes
ADR-0092 whole and states the rule as the code on `main` follows it, the clauses those ten wrote
against ADR-0092 included, so the chain ends here. The ten stay in force for their other
decisions.

Two things stay with other records: the bidi base direction, which is the paragraph's explicit
direction set on the builder (flui-painting `ARCHITECTURE.md`, mapping decision 12), and
numeric text sizing (ADR-0183).

ADR-0092's measurements (the shaping spike, the `arabic_mixed` glyph-count difference, the
startup and memory bench, the upstream `Item`-boundary reading) stay in its body as the record of
why the migration was accepted; this record cites them there.

### What changed from ADR-0092

Where ADR-0092's text and the code disagree and no record's `Supersedes` line names the clause
(where a later record brought the change, the row names it):

| ADR-0092 says | The code does | Evidence |
|---|---|---|
| Parley 0.11.1 and fontique 0.11.1 | Parley 0.14.0, over `parley_engine` 0.14 and fontique 0.14 | `Cargo.lock` |
| `deny.toml` lets `winit` and `convert_case` depend on `unicode-segmentation` | `convert_case` alone; no `winit` in the graph depends on it | `deny.toml:153-155`, `Cargo.lock` |
| Each painter owns its atlas, one per window; a shared `GpuContext` atlas is ADR-0091's proposal | The painter of a `GpuContext` owns the atlas, and one context's painter serves every surface of it (ADR-0305) | `crates/flui-engine/src/gpu_context/warmup.rs` (`take_painter`), `painter.rs:304-316` |
| `clippy.toml` holds no `#[expect]`ed lock site in `flui-painting` since step 6a | Two, off the text path, each a `CrossThreadMutex` (ADR-0418): `HostFaceCache` and `RegisteredFaces` (ADR-0505) | `crates/flui-painting/src/text_layout/collection/host_face_cache.rs`, `crates/flui-painting/src/text_layout/registered_faces.rs` |
| The collection is fed once per app | Once per app; a development restart builds a fresh collection from the faces the feed delivered, without a second scan (ADR-0393 §4) | `HostFaceCache::collection`, `crates/flui-painting/src/text_layout/collection/host_face_cache.rs` |
| Without `bundled-fonts`, an unbound generic takes the host scan's pick | That, and with no host face either, the first registered family that sets Latin text binds every generic | `FontCollection::new` docs, `crates/flui-painting/src/text_layout/collection.rs` |
| A `GlyphKey` holds face, glyph, size, variation, x bin, hinting and synthesis | Those and an MSDF flag (ADR-0413 §3) | `crates/flui-painting/src/glyphs/key.rs:149-165` |
| Each `RenderParagraph` shapes its own `Layout` | Still one layout per paragraph; the context's cache keeps a text the second time it is shaped, and later layouts of it share or break that shaping (§1) | `crates/flui-painting/src/parley_text/shape_cache.rs`, flui-painting `ARCHITECTURE.md` ("Text") |

How does FLUI shape, measure, paint and rasterize text, with fonts that an application, a package
or the host adds at any time, on several UI runtimes, without process-global state and without a
lock on the frame path?

## Decision drivers

- Painted as measured (ADR-0065): measurement, paint, carets and hit-testing read one layout.
- The frame path is synchronous and takes no lock of FLUI's (AGENTS.md, "Design stance").
- No process-global state (ADR-0097): fonts belong to an app, passed down explicitly.
- A face registered at any time reaches measurement, paint and carets at the next frame, with no
  code in the render object that measured.
- The engine and any second raster backend name no shaper: a run is FLUI's type.
- One Unicode source for shaping, editing and hit-testing, so their boundaries agree.
- Text naming no family measures alike on every host; a character the host can draw is drawn.
- The first frame does not wait for the host's fonts.

## Considered options

1. **Parley over one shared fontique collection, a text context per UI runtime, neutral runs on
   the display list** (ADR-0092's design, as built).
2. **`parley_engine` alone, with FLUI's own line breaking.** Parley split in 0.12 into
   `parley_engine` (itemization, shaping on HarfRust, ICU4X analysis) and `parlance` (property
   types), with `parley` the layout over them; 0.14 adds reshaping at line edges.
3. **cosmic-text 0.19 with a `FontSystem` per UI runtime.**
4. **HarfRust and `skrifa` directly, with FLUI's own itemization, fallback and font database.**
5. **The platform's text stack in production** (DirectWrite, Core Text).

## Decision

Chosen option: 1, because it is the only one where one layout serves measurement, paint and carets
on every target, with no FLUI lock and no font state outside an app, while the code FLUI owns stays
at the policy (family rule, fallback order, neutral runs) and not at line breaking or bidi.

### §1. Parley shapes and lays out each paragraph once, and that layout is the paragraph

`flui-painting` shapes on Parley through `TextContext::shape(ParagraphSpec)`: one ranged builder
per paragraph, the defaults first, then each span's style over its byte range
(`parley_text/shape/shaper.rs`). The text of a `TextPainter` is one paragraph here, the line breaks in it
included, and a long text that is edited is cut into blocks with a layout each (ADR-0492). The resulting
`ParagraphLayout` answers size, baselines and intrinsics, turns into the `ShapedParagraph` paint
records (§4), and answers every caret, selection, word-boundary and hit query
(`parley_text/caret.rs`); a query never shapes. Another width keeps the shaping: the size there comes from
the sums Parley's breaker would make of it, and Parley places the lines when something reads where they
stand (ADR-0491). A label (a text on one line, in one style, left to right, at most 256 bytes long) is
held as its glyphs and no layout, and shaped once more for the first box that breaks it (ADR-0533).
No build feature selects another shaper or measurement.

- A style's family is resolved by FLUI's rule (§7) before Parley sees it.
- An overlong word breaks between glyphs (`OverflowWrap::BreakWord`).
- `"A\n"` is two lines. CR LF breaks once: the painter hands Parley each CR directly before an
  LF as a space, the CR's one byte, so every byte offset stays valid for the text.
- Truncation keeps the lines the metrics keep, and the ellipsis is shaped into the last kept line.
- Lines align inside the allocated box with Parley's native alignment (ADR-0114).
- A caret is per scalar (a proportional slice inside a cluster of several), a hit snaps to the
  nearest grapheme boundary, a selection box covers one bidi direction on one line, and a caret
  never passes the kept text (flui-painting `ARCHITECTURE.md`, mapping decisions 15 and 19).
- The context's shape cache finds a text by what shapes it: its characters and the sizes, fonts,
  spacing and direction of its spans, and no colour, box, alignment, line limit or ellipsis. A
  layout of a kept text in the same box, or in one its lines fit as they stand, shares the kept one
  and its painting; any other finds its lines anew from the shaping (ADR-0491) and shapes nothing,
  but for the first one a text held as a label alone does not answer (ADR-0533). A text shaped once is remembered by its hash alone and kept the second time, and so is each further
  layout of it, up to 16 of one text. The cache remembers about 65 536 hashes and holds at most
  65 536 paragraphs, none above 36 KiB by its estimate. A paragraph a painter holds stays, since
  letting it go would give nothing back; of those nothing shows it keeps 32 MiB from one frame to the
  next, and drops first the ones no later layout found: it has the labels of a page of a few thousand
  rows beside the page that is shown, so a page shown again is not shaped again, where Skia's 128
  entries hold one screen. It drops them all on a collection generation change and on `reclaim`.

### §2. One add-only font collection per app, handed down; its generation is the change event

`flui_painting::FontCollection` wraps a fontique `Collection` in shared mode. It offers
`register_font` and no removal, so a glyph key never outlives its face. `FontCollection::generation`
rises once per registration that added a face, and once when a host feed changed the collection
(§7); that rise is the font-collection-changed event.

The app's collection lives in `flui-app`'s `SharedEngineServices`, one per owner thread (one per
app, ADR-0266), and reaches each UI runtime only as the `fonts` argument of `UiRuntime::try_new`.
The services are held in the host's one granted ADR-0097 cell, the `APP_RUNTIME` `thread_local!`
(`AppRuntime::services`), which also holds the UI runtime and so its text context (§3); text adds
no `static` or `thread_local!` of its own, and none other holds a collection, a context or a
scan. A reader holds that rule (AGENTS.md, "Rules a reader holds"; ADR-0371 removed the
`xtask globals` gate that held it).

`flui::app::register_font` (`flui_app::register_font`) is the app's door. The collection judges the
bytes on a scratch collection first, so bytes with no face it can measure are refused
(`RegisterFontError`) and change nothing; the door also refuses bytes already registered
(`FontRegistrationError::AlreadyRegistered`), which lay nothing out again. A call before the app's first UI runtime is checked
(`FontCollection::check_font`) and held, and the collection is built with it. A call on a thread
that never runs the app changes nothing the app measures or paints.

After a change, every top-level owner turn tells each UI runtime (`UiRuntime::fonts_changed`, on
its own owner turn). Each `PipelineOwner` records, per loan of the text context (§3), the node the
loan was for; its drain before the next frame compares the generation with the last one it
applied and marks every recorded node for layout and paint (`PipelineOwner::apply_font_change`).
A render object needs no code of its own to be laid out again.

A development restart replaces the collection with a fresh one built from the faces the host feed
delivered (`HostFaceCache`), so the earlier application's registrations are gone and the host is
not scanned again (ADR-0393 §4).

### §3. Each UI runtime owns its text context; a pipeline lends it per measurement; no FLUI lock

Each UI runtime owns one `flui_painting::TextContext` (Parley's `FontContext` and `LayoutContext`
over a clone of the collection, and the shape cache), built in its constructor and dropped with it.
`TextContext` is `Send` and used through `&mut`, so layout on one UI runtime never waits on
another's shaping.

The UI runtime shares it with each presentation's pipeline as `flui_rendering::TextContextHandle`
(`Rc<RefCell<TextContext>>`, `!Send`). `PipelineOwner::new` and `new_with_capacity` take the handle;
there is no constructor without one and no `Default`. A pipeline with no UI runtime behind it (a
test, the hot-reload plugin image) passes `TextContextHandle::standalone()`, a context over a
collection of its own with the embedded faces. The plugin image is a UI runtime of its own for
text: faces the host registers do not reach it, and its atlas draws from owned font sources
(ADR-0108).

Layout, intrinsic, dry-layout, dry-baseline and paint contexts lend the context as a scoped
`TextContextMut` through `ctx.text()`. Raw query hooks and erased layout hooks receive the whole
mutable query context, so a loan held across a child query or an erased child layout does not
compile (ADR-0183). An independently held alias that overlaps a loan gets
`RenderError::TextContextBusy`: no panic, no poisoned node, no automatic retry. A frame that unwinds
leaves the same owner, and so the same context, in its slot.

The text path takes no FLUI lock: `flui-painting`'s `clippy.toml` disallows `Mutex` and `RwLock`.
Its two `#[expect]`ed sites are each a `CrossThreadMutex`: `RegisteredFaces`, taken by a registration and an
install of the fallback order (ADR-0505), and `HostFaceCache`, taken by the host feed as it
lands and by a development restart, never while measuring, shaping or painting (ADR-0418).
fontique's own lock is outside that check: in shared mode a registration writes under fontique's
mutex and bumps a version, and each clone deep-copies the data at its next query only when the
version moved, one atomic load otherwise (`sync_shared`). A path source takes the shared source
cache's lock on a local miss: its first load in a context, and its next load after `reclaim`
pruned the source cache. A frame takes no lock only when no registration moved the version and
every path source it shapes with hits the context's local source cache.

### §4. Shaped runs cross the display list in FLUI's own type

`DrawOp::Paragraph { paragraph: Arc<ShapedParagraph>, offset, color }` carries the paragraph that
measured. A `ShapedParagraph` holds its text, size, line count, ink bounds, a table of faces
(`faces: Box<[FontFace]>`, each a `FontBlob`, the font bytes with the id keys name them by, and a
face index) and runs. A run names its face by an index into that
table, its size, its normalized variation coordinates (raw), its synthesis, its colour and its
glyphs (id and logical position). Nothing in it names Parley, fontique, `skrifa` or cosmic-text.

- The face table is per paragraph, not per frame: a retained layer replays a paragraph recorded
  frames earlier, and the blob handle keeps fontique's weakly cached blob, and its id, alive.
- A run carries a colour and no other paint attribute. A span's background is a filled rectangle
  per line box, and each shadow is a `DrawOp::ParagraphShadow` over the casting spans' glyphs,
  recorded before the paragraph (ADR-0309); a decoration is drawn as rectangles or paths from the
  font's metrics (ADR-0310).
- Placement is the raster side's, since only replay knows the device transform:
  `ShapedRun::placed_glyphs(key, whole, offset, scale)` floors the pen into a whole column, bins
  its fraction to a quarter pixel with one rule for every sign, and puts the row at
  `round(baseline × scale)` plus the floored vertical offset. Parley's layout is unquantized, so
  the baseline rounds once, at placement.
- The engine names no shaper crate in its source or manifest.

### §5. A glyph key carries font identity; rasterization is a raster-side trait

`flui_painting::glyphs::GlyphKey` is the face (`FaceKey`: blob id and face index), the glyph id,
the size rounded to a quarter device pixel (`GlyphKey::rounded_size`), an interned variation
instance (`VariationId`, which carries the identity of the `FontRegistry` that minted it), a
horizontal quarter-pixel bin, hinting, the MSDF flag, synthesis, and the foreground of a `COLR`
glyph whose paint reads one (ADR-0413 §2). It has no vertical bin, since placement floors the row
before binning. A size under half a step rounds to zero, which no rasterizer draws.

`GlyphRasterizer { type Key; fn rasterize(&mut self, key) -> Option<GlyphImage>; }` turns a key into
a bitmap; `None` means "not placed", and the atlas asks again at the next use. A rasterizer is
deterministic per key. The `GlyphImage` it returns is admitted by `GlyphImage::try_new`, which
checks its byte length, and the atlas trusts that invariant; a page that grows copies the texels
it holds and asks the rasterizer for nothing (ADR-0122).

The implementation is `FontRasterizer` over `skrifa` and `zeno`, which draws outlines with cached
hinting instances, `COLRv0`/`COLRv1` paint graphs, `CBDT`/`sbix` bitmap strikes and 3-channel MSDF
fields (ADR-0413). It owns a `FontRegistry`, append-only: recording a paragraph registers each
run's face from its blob and interns the run's coordinates (`FontRegistry::prepare_run`), so a key
stays valid after fontique's source cache drops the file.

The engine's atlas is `GlyphAtlas<FontRasterizer>` (`TextAtlas`), owned by the painter of a
`GpuContext`, which serves every surface of that context through its raster executor (ADR-0305).
Rasterization runs outside shaping and shares no state with a UI runtime. One shaper on every
target; only the rasterizer and hinting may differ by platform.

### §6. ICU4X is the one Unicode source

Grapheme and word boundaries for hit-testing, word selection and the editor come from ICU4X's
segmenters, the data Parley clusters with: `flui_painting::text_boundaries` (grapheme steps, cluster
ranges, word segments, each query segmenting from the start of its line). `flui-widgets`' editor
steps through them. No FLUI crate depends on `unicode-segmentation`, `unicode-script` or
`unicode-bidi`; `deny.toml` bans `unicode-segmentation` with `convert_case` as its one allowed
dependent. Parley's `complex-scripts` feature stays off and no dictionary or LSTM data is built, so
CJK and Thai word selection is per character.

### §7. Host fonts come from one discovery, resolve by one rule and fall back in one order

The faces a build embeds are in every collection from its construction: Roboto with
`bundled-fonts` (default), each icon face with its own feature, turned on by the package that draws
with the family (ADR-0397). The host's faces come from one fontdb scan the app's services own
(`HostFonts::scan`, a value dropped once the collection is fed; fontique's `system` feature is not
built, since it reaches `windows`, which tier S forbids).

- **One family rule.** `resolve_family_name` resolves a style against the families the collection
  holds, spelled exactly as the fonts name them, and Parley is handed that one family. A missing
  family never takes its space from an emoji face.
- **One fallback order.** Past that family, each script's list is the host's answer for the
  script, FLUI's table for it, the host's common list, FLUI's common list, then the sans-serif
  generic's family, each face once (ADR-0271), and past them the faces the application registered
  (ADR-0505). A text in a language with Han faces of its own starts
  its Han list with them
  ([ADR-0574](ADR-0574-a-text-names-its-language-and-the-language-picks-its-glyph-forms-and-its-han-faces.md) §3).
  The emoji generic is the host's emoji faces, then
  `fallback_tables::emoji`, the registered colour faces, then that common list (ADR-0270). A face with colour glyph tables
  that the host's answer names in a script or common list moves to the emoji generic; FLUI's
  common table is not filtered, so the colour emoji face it names (`Noto Color Emoji`,
  `Segoe UI Emoji`, `Apple Color Emoji`) is in every script's list when the collection holds it.
  A character no listed family covers is `.notdef`.
- **One set of generics.** The six generics a style names (sans-serif, serif, monospace, cursive,
  fantasy, `system-ui`) are Roboto with `bundled-fonts`, and a feed rebinds none of them; without
  it an unbound one takes the scan's pick of a family that sets Latin text, and `system-ui` names
  sans-serif's. The emoji generic is not among them: the feed writes it (above).
- **A host face joins only the bundled family, only at a heavier weight it lacks, and no host icon
  face.** A feed adds a face of a family the collection holds when it starts only when every face
  of that family is a text face the build embeds, the face is SemiBold or heavier, and none of the
  family has its width, style and weight (ADR-0451); a family the application registered takes
  none, and no face of the two icon families joins, embedded or not (ADR-0397 §2).

`FontCollection::with_host_feed` returns the embedded-face collection and a `HostFontFeed`.
`flui-app` runs the feed on a thread of its own, `flui-host-fonts`. The feed asks the platform
for its fallback answer through `flui-native` (`HostFontFeed::with_system_fallback`), scans, then
registers one file per registration, each source first read on a scratch collection under a caught
panic, so a file that panics or holds no family is skipped and fontique's lock is never poisoned.
The registration reads a path source again, so the trial covers a file that panics on every
read, not one replaced between the trial and the registration. The families the feed leaves out
are those the collection holds when the feed starts, so an app family registered while the feed
runs may also receive the host's faces of the same name, depending on which comes first; that is
accepted. When it ends, the generation rises once if it added a source, bound a generic or
reordered a list, and also if it unwound. The thread then wakes the owner, keeps the collection's
one `FallbackOrder` and serves locale changes (ADR-0271 §4). The thread is detached: one still
feeding when the loop exits only adds faces to a collection no UI runtime reads any more, and its
wake reaches no loop. Without `bundled-fonts` the faces are fed
before `with_host_feed` returns, so the first frame has a face. If no thread starts, and always on
wasm32, the feed runs on the owner thread. Headless hosts, the testing kit and the web get no
platform answer, so their order is FLUI's tables alone.

### §8. Shaping stays in `flui-painting`

There is no `flui-text` crate. One is considered only if `cargo build --timings` shows shaping
separating from recording.

### Consequences

- Good, because a face registered anywhere in the app reaches measurement, paint and carets on
  every UI runtime at the next frame, through one generation.
- Good, because two UI runtimes shape in parallel with no FLUI lock, and the engine replays runs
  with no shaper dependency.
- Good, because the first frame does not wait for the host: the owner thread pays about 17 µs for
  the embedded collection and the feed handle (ADR-0092, "Startup cost and retained memory").
- Bad, because text in a host-only family, or in a script only a host face covers, is laid out in a
  fallback face first and again when the feed lands, and every text node is laid out once more then.
- Bad, because a registration deep-copies fontique's data into each context once, and a laid-out
  paragraph keeps about 66 bytes per character: a long document is laid out by a virtualized list,
  or, as one text that is edited, by `LongTextPainter` (ADR-0492).
- Bad, because the raster registry keeps every blob a key named for the atlas's life.
- Neutral, because CR LF, hard breaks, synthetic bold and alignment follow Parley where Flutter
  differs; flui-painting `ARCHITECTURE.md` lists each (mapping decisions 15 and 18).

### Confirmation

- §1: `tests/text_context.rs`, `tests/text_painter_unit.rs` and `caret_contract` (`crates/flui-painting/tests/main.rs`), with
  `a_lam_alef_ligature_is_one_glyph_and_two_caret_stops`, `a_combining_mark_is_one_hit_target` and
  `a_zwj_family_is_one_hit_target`; `crlf_breaks`,
  `a_trailing_newline_is_a_line` and `parley_metrics_round_to_todays_baseline`
  (`tests/parley_metrics_oracle.rs`); `truncated_paragraph_paints_what_it_measured`;
  `tests/shape_cache.rs`; `word_boundaries_agree_with_the_layouts_clusters`.
- §2: `a_face_registered_after_the_fork_shapes_in_every_ui_runtime` (`tests/text_context.rs`);
  `registration_contract` (`src/text_layout/collection/tests.rs`);
  `a_face_registered_on_the_collection_reaches_measurement_paint_and_carets`
  (`tests/font_registration.rs`); flui-runtime's `ui_runtime::tests::font_registration`
  (`a_face_registered_after_start_re_lays_out_text_in_every_ui_runtime_on_the_next_frame`,
  `a_face_registered_before_the_ui_runtime_is_built_measures_on_its_first_frame`,
  `a_font_change_notice_requests_a_redraw_for_every_presentation`); flui-rendering's
  `tests/text_context.rs` (`a_font_change_marks_only_the_nodes_that_measured_text`); flui-app's `owner_dispatch::tests`
  (`a_registration_notifies_every_ui_runtime_window`,
  `a_duplicate_registration_is_refused_and_notifies_nothing`, and for "a call on a thread that
  never runs the app changes nothing" `a_registration_on_a_thread_that_runs_no_app_leaves_the_app_alone`)
  and `runtime::tests`
  (`the_runtime_launches_one_host_feed_for_every_ui_runtime`, `two_runtimes_hold_different_collections`);
  the restart rows ADR-0393 lists for §4.
- §3: the compiler: the trybuild fixtures `context_free_pipeline`, `default_pipeline`,
  `text_loan_across_query` and `text_loan_across_erased_layout` (`crates/flui-rendering/tests/compile_fail/`);
  clippy `disallowed-types` in `crates/flui-painting/clippy.toml`;
  `two_ui_runtimes_shape_in_parallel`; flui-runtime's `two_ui_runtimes_hold_contexts_over_the_one_collection_they_were_given`,
  `dropping_a_ui_runtime_releases_its_text_context`, `a_second_presentation_adds_no_text_context`,
  `two_ui_runtimes_measure_text_through_their_own_contexts` and
  `every_presentation_pipeline_holds_the_ui_runtimes_text_context`; flui-rendering's
  `a_layout_that_panics_while_holding_the_text_context_releases_it`,
  `intrinsic_and_dry_queries_measure_through_the_pipelines_context`,
  `shared_text_alias_refuses_raw_queries_and_recovers` and `tests/frame_unwind.rs`;
  `a_competing_text_loan_waits_for_an_explicit_input_change`
  (`crates/flui-runtime/tests/contracts/text_frame.rs`);
  `a_plugin_pipeline_measures_through_the_context_it_is_given` (flui-hot-reload).
- §4: `the_engine_does_not_shape` (`crates/flui-engine/src/tests/paragraph_readback.rs`), over the
  engine's source and manifest; the readback table `parley_runs_read_back` (`a_2x_baseline_row`,
  `arabic_rtl_right_aligns_each_line`, `colour_emoji_on_line_two`);
  `paragraph_extent_covers_every_rasterized_glyph` (`tests/damage_extent.rs`); the confirmations of
  ADR-0309 and ADR-0310.
- §5: `rasterizer_matches_the_recorded_reference`, `rasterizing_a_key_twice_draws_the_same_bitmap`
  and `glyph_image_admission` (`tests/parley_oracle.rs`);
  `a_held_blob_keeps_its_keys_across_a_prune` (`src/text_layout/context.rs`); the confirmations of
  ADR-0122 and ADR-0413.
- §6: `cargo deny check bans`; `the_editor_steps_the_graphemes_the_painter_snaps_to`
  (`crates/flui-widgets/tests/editable_text.rs`) and `text_store_kit`.
- §7: `family_resolution` (`a_style_resolves_by_the_family_rule`,
  `a_missing_family_never_takes_its_space_from_an_emoji_face`) and
  `a_host_face_joins_a_bundled_family_with_a_weight_it_lacks`,
  `a_missing_path_is_skipped_and_the_feed_completes`,
  `a_source_that_panics_is_skipped_and_the_collection_stays_usable` and
  `a_host_never_supplies_an_icon_family_flui_embeds` (`src/text_layout/collection/tests.rs`);
  `fallback_chain`'s `platform_tables_match_the_recorded_lists`, `a_platform_chain_picks_han_by_locale`,
  `the_host_answer_precedes_the_tables`, `the_emoji_generic_starts_with_the_colour_faces`,
  `a_colour_face_in_a_text_list_moves_to_the_emoji_generic` (a face with colour glyph tables in
  the host's answer moves to the emoji generic) and `the_sans_serif_family_ends_every_script_fallback`;
  `tests/font_registration.rs` (`a_host_feed_raises_the_generation_once`,
  `a_host_fallback_face_draws_a_script_the_tables_miss`); `measured_width_equals_painted_width_on_host_faces` and
  `every_family_the_host_scan_finds_resolves_in_the_collection` (`tests/host_faces_oracle.rs`);
  flui-runtime's `the_first_frame_renders_bundled_text_before_the_host_feed_lands` and
  `text_in_a_host_only_family_re_lays_out_when_the_feed_lands`; flui-app's
  `the_host_feed_runs_off_the_owner_thread_and_wakes_once` and
  `a_landed_host_feed_wakes_every_ui_runtime_window`. No test holds the feed run on the owner
  thread when no thread starts, nor on wasm32. The startup and memory figures come from
  `cargo bench -p flui-painting --bench text_startup`.
- §8: the workspace manifest's members, which hold no `flui-text`; a new crate is read against
  `docs/crates.md` before a merge.

## Pros and cons of the options

### 1. Parley, a shared collection, a context per UI runtime, neutral runs (chosen)

- Good, because line breaking, bidi reordering, alignment and cluster data come from one
  maintained layout, and 0.14's reshaping at line edges arrives with a version bump.
- Good, because fontique's shared mode gives every UI runtime the same faces with one atomic load
  per query and no FLUI lock.
- Bad, because FLUI adapts Parley in places: the CR LF substitution and ADR-0114's doc-hidden
  `set_prior_line_width` adapter for alignment.
- Bad, because fontique's shared mode takes a `std::sync::Mutex` that a panic would poison, which
  is why the feed reads each source on a scratch collection first.

### 2. `parley_engine` alone, FLUI's own line breaking

- Good, because the CR LF rule and alignment widths would be FLUI's code, with
  no doc-hidden adapter.
- Bad, because FLUI would own UAX #14 breaking, UAX #9 L1 reordering after breaking and the
  reshaping at line edges that Parley 0.14 just added, each a source of the cluster and caret
  disagreements §1 exists to remove.

### 3. cosmic-text 0.19 per UI runtime

- Good, because it is one crate with its own font system and editor.
- Bad, because each UI runtime would scan and hold its own database, its rasterization path is
  `swash` (ADR-0413 removed it for duplicate `skrifa` copies), and it was the slower one in
  ADR-0092's spike of 2026-09-26: on 1,000 lines, shaping on Parley 0.11.1 and
  rasterizing with swash ran 1.14 to 2.04 times faster than cosmic-text. No run since measures
  Parley with `FontRasterizer` against cosmic-text.

### 4. HarfRust and `skrifa` directly

- Good, because no fontique lock and no `parley` API between FLUI and the shaper.
- Bad, because itemization, script and locale fallback, the font database and line layout would
  all be FLUI's, which is Parley rewritten.

### 5. The platform's text stack

- Good, because each platform's text matches its native applications.
- Bad, because line breaks and widths would differ by platform, so text naming no family would
  not measure alike on every host; only rasterization and hinting may vary (§5).

## More information

ADR-0092's body keeps the shaping spike (branch `spike/parley_atlas`), the `arabic_mixed` table,
the `text_startup` figures and the upstream `Item`-boundary reading. Revisit §7's feed when
fontique's `load_fonts_from_paths` or shared mode changes how a registration copies its data.
