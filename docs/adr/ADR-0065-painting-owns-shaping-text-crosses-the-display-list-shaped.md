# ADR-0065: Painting owns shaping; text crosses the display list shaped

*Text was shaped twice — once to measure in `flui-painting`, once to paint in
`flui-engine` — and only the first shaping knew about `maxLines` and the
ellipsis. One shaper, one font door, and a shaped paragraph on the wire make
"painted as measured" true by construction instead of by two copies agreeing.*

---

- **Status:** Accepted (2026-09-18)
- **Amended by:** [ADR-0092](ADR-0092-per-realm-text-over-parley.md) (part 1: the process-wide
  font doors became a per-UI runtime context over one collection; part 2: the `Paragraph` payload is
  a `ShapedParagraph`)
- **Date:** 2026-09-18
- **Revised:** 2026-10-11: original font-system doors are explicitly historical; live font registration and paragraph authority were ADR-0092's and are now [ADR-0416](ADR-0416-text-shapes-per-ui-runtime-over-parley-and-crosses-the-display-list-as-neutral-runs.md) §2 and §4.
- **Revised:** 2026-11-03 — a span recolour rebuilds the paragraph from the measuring layout
  without shaping (Part 2).
- **Superseded-by:** [ADR-0309](ADR-0309-every-text-paint-attribute-crosses-the-display-list.md)
  for Part 2's "one `Paragraph` op on the wire" only: a paragraph also crosses as the shadows
  its spans cast and the rectangles of their backgrounds.
  [ADR-0397](ADR-0397-an-icon-face-is-in-a-binary-only-where-a-package-or-the-application-asks-for-it.md)
  for the Decision's clause that each icon family is embedded behind `bundled-fonts`: an icon
  face has a feature of its own.
- **Deciders:** @vanyastaff
- **Original scope (2026-09-18):** `flui-painting`'s font-system surface (`SharedFontSystem`,
  `Shaper`, `fonts`), its `TextLayout`/`TextPainter` paint path, the
  `DrawCommand` text vocabulary, and `flui-engine`'s `TextRenderer`. Amends
  [ADR-0016](https://github.com/vanyastaff/flui/blob/6af2cf426809dbf8a33bbb415e904f0bfdc847c4/docs/adr/ADR-0016-unified-font-system-registration.md): the shared
  `FontSystem` was the boundary; this changed who could mutate it and what
  the engine read. That predecessor is retired; current shared collection and
  per-UI-runtime shaping ownership are ADR-0416 §§1–5.

---

## Context

Three facts, each verified in the tree on 2026-09-18:

1. **Two shapers.** `TextPainter::paint` discarded its shaped `TextLayout`
   and recorded `DrawCommand::DrawTextSpan { span, size, wrap_width, .. }`;
   the engine re-shaped the span with its own copy of the style→attrs
   mapping, bound `size: _`, and had no notion of `max_lines` or an
   ellipsis. A paragraph measured as one line ending in "…" painted as the
   whole string. Issue #929 ("measured in one font, painted in another") was
   this defect surfacing once; `ResolvedFont` patched that instance.
2. **No invalidation.** `TextPainter`'s layout cache and the engine's two
   shaped-buffer caches never learned that `register_font` had run; text laid
   out in a fallback face stayed there until its constraints changed.
3. **The wrong door.** `SharedFontSystem::with_mut` handed out
   `&mut FontSystem` under a non-reentrant `parking_lot::Mutex`, so any text
   API called inside the closure deadlocked (documented, not enforced), and
   it bumped the database generation on every call — including the engine's
   per-frame shape — so `InstalledFamilies` rebuilt its family index over
   every host face once per paragraph per frame. And the embedded baseline
   faces (Roboto, Material Icons, Cupertino Icons) were loaded by the engine,
   so a headless widget test measured an `Icon` in whatever fallback the host
   offered while the live app painted it from the embedded font — the
   measure/paint split ADR-0016 exists to close, reopened in the test tier.

glyphon (the engine's rasteriser) consumes a `&cosmic_text::Buffer`; it
cannot take glyph runs. So "glyph runs on the wire" is not a wire change but
an engine-owned rasteriser, which is its own project.

## Decision

### Part 1 — original font-system doors (replaced by ADR-0092)

`SharedFontSystem` exposes exactly:

- `shape(|shaper: &mut Shaper| …)`: holds the lock, exposes
  `Shaper::resolve_font` and `Shaper::font_system`, never bumps the
  generation. Resolution and shaping happen under one acquisition, so the
  "resolve before `with_mut`, never inside" deadlock has no reachable shape.
- `add_face(&[u8])`, reached through `FontCollection::register_font`: the
  only mutation of the database, append-only, bumps `generation()`. A face is never removed, so a font id recorded
  anywhere stays valid for the life of the process.
- `generation()`: what every cache of shaped text keys on.
  `TextLayoutCache` re-lays-out when it moves; the engine drops its buffer
  caches at the next frame boundary when it moves.

`with_mut`, `resolve_font`, and `resolve_fonts` are gone. The embedded
faces move to `flui_painting::fonts` behind the default-on `bundled-fonts`
feature and are installed at font-system construction — Roboto when the host
database is empty, each icon family when absent — before the generic
families are bound. The engine never touches `db_mut`.

The original `SharedFontSystem` doors above are removed. Under ADR-0416 §§2–3,
`FontCollection::register_font` admits a face to the shared collection and each
UI runtime owns its shaping context. The collection generation reaches measured
render objects at the next frame, and paint consumes the carried shaped runs.

### Part 2 — one `Paragraph` op on the wire

`DrawCommand::DrawText` and `DrawTextSpan` are replaced by
`Paragraph { layout: Arc<TextLayout>, offset, color }`, recorded by
`Canvas::draw_paragraph`. `TextPainter::paint` records the very `Arc` it
measured (`Arc::ptr_eq` is the contract). `TextLayout` is immutable after
construction (its caret query walks the laid-out runs, lock-free). The
engine reads `TextLayout::buffer()` and hands it to glyphon; its shaper, its
two caches, and its style→attrs copy are deleted. The root colour rides on
the op, so a root-only recolour is `Invalidation::Paint` with the same
shaped buffer; a span colour is baked into the layout's attrs, so a span
recolour is `Invalidation::Layout` and shapes once at the next layout
(`TextPainter::set_text` classifies by comparing the per-run colours).
`FramePainter::draw_text` (the hand-driven painter's plain-text
convenience) shapes through `TextLayout` and records a paragraph.

**Amended by ADR-0092 §10 step 4.** The paragraph on the wire is an
`Arc<ShapedParagraph>` built from the Parley layout that measured it, not an
`Arc<TextLayout>`; painted-as-measured still holds by identity. The engine's
public `draw_text` is gone: the performance overlay's labels are shaped through
the UI runtime's `TextContext` at scene assembly into the chunk the overlay publishes
and the engine replays them, and a hand-driven painter shapes a paragraph
itself and calls `draw_paragraph`.

**Amended 2026-11-03: a span recolour shapes nothing.** A colour is not shaped:
Parley splits shaping items on font properties, never on the brush. The brush a
glyph run carries is the index of its paint run (adjacent non-empty spans that
paint one colour), and the layout keeps each paint run's colour beside its runs.
`TextPainter::set_text` gives a span recolour's colours to the cached layout and
builds a new `Arc<ShapedParagraph>` from that same layout, so painted-as-measured
still holds by the identity of the layout that measured (ADR-0416 §4), and the
recolour is `Invalidation::Paint`. A root-only recolour keeps the very `Arc`, as
before. A recolour that gives two spans of one paint run different colours
splits a glyph run, which only a new layout does: it stays
`Invalidation::Layout`. The sentences above that make every span recolour a
layout change record the original decision.

## Consequences

- `max_lines`, the ellipsis, per-span styling: painted as measured, by
  construction. The engine loses its shaper and both buffer caches (~600
  lines); a mechanical guard pins that no `set_text`/`set_rich_text`/
  `shape_until_scroll` exists in `flui-engine`.
- A paragraph's recorded bounds are its laid-out lines' box (offset +
  longest line × height), tighter than Flutter's `Offset.zero & size` box
  of the render object; the ink is inside either.
- The structural snapshots print what reached the shaper per run (family,
  weight, style, size, span colour) instead of the span tree's requested
  styles — so a pinned face set that carries no bold face now shows
  `weight=400`, which is what is painted.
- `cosmic_text::Buffer` was reachable through one painting accessor
  (`TextLayout::buffer`), inside the ADR-0016 boundary and named as the
  accessor a future engine-owned rasteriser deletes — ADR-0067 deleted it
  the same day.
- A headless process measures icons in the face the app paints.
  **Unasserted:** no test pins this.
- **The former registration gap is closed by ADR-0092 §2.** A collection generation
  change reaches every owning runtime; its pipelines mark the render objects that
  measured through that runtime's context for layout and paint at the next frame.
- **The former ambient context deferral is implemented by ADR-0092 §3.** Pipelines
  borrow the runtime-owned shaping context explicitly; the process `OnceLock` font
  system and its shared-font-system door are removed.

## Alternatives rejected

- **Glyph runs on the wire now.** Requires an engine-owned rasteriser
  (swash + atlas + mask pipeline); glyphon's internals are `pub(crate)`.
  It is the end state (Skia `SkTextBlob`, Impeller `TextFrame`, GPUI
  `ShapedRun`), and the `Arc<TextLayout>` handle survives it — the accessor
  changes, not the wire type.
- **Unshaped text plus `max_lines`/`ellipsis`/`ResolvedFont` fields.**
  Keeps two shapers; every shaper feature (alignment, decorations, shadows)
  stays a two-crate change — the "manage the divergence" trap ADR-0016
  already rejected.
- **Keep `with_mut`, add `generation()`.** The deadlock stays representable
  and every engine shape keeps rebuilding the family index.

## Replacement tests

Part 1: `a_face_registered_on_the_collection_reaches_measurement_paint_and_carets`
(`crates/flui-painting/tests/font_registration.rs`). That shaping leaves the
generation alone, that a registration moves it exactly once, and that an
empty host database receives Roboto and both icon faces:
**Unasserted:** no test pins this.

Part 2: `a_truncated_paragraph_paints_exactly_the_lines_it_measured`
(records the measured `Arc`, one line, ellipsis in the text) and
`a_recolour_paints_what_a_fresh_layout_paints`
(`crates/flui-painting/tests/text_overflow_unit.rs`);
that `max_lines: 1` reaches the composited picture as one line through the
`Text` widget is **Unasserted:** no test pins this (the widget wires
`max_lines` but not `TextOverflow::Ellipsis`, a gap this ADR names and does
not close);
the mechanical `the_engine_does_not_shape`
(`crates/flui-engine/src/tests/paragraph_readback.rs`).
Flutter's `text_painter_test.dart` maxLines/intrinsics block is
`skip: true` upstream (#13512); the paint half the reference covers in
`rendering/paragraph_test.dart` is what these replace.
