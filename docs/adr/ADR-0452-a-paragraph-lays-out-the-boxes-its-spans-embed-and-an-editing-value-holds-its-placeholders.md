# ADR-0452: A paragraph lays out the boxes its spans embed, and an editing value holds its placeholders

- **Status:** Proposed (2026-12-15)
- **Date:** 2026-12-15
- **Related:** [ADR-0416](ADR-0416-text-shapes-per-ui-runtime-over-parley-and-crosses-the-display-list-as-neutral-runs.md)
  (§1: Parley lays a paragraph out once and that layout is the paragraph; §6: ICU4X is the one
  source of boundaries),
  [ADR-0183](ADR-0183-explicit-numeric-text-sizing.md) (text sizing is not one linear factor),
  [ADR-0090](ADR-0090-ime-pull-text-store-contract.md) and
  [ADR-0142](ADR-0142-text-store-commit-gate-and-owner-code-containment.md) (the text store, its
  sessions, the one write-back and the generation that drops a stale one),
  [ADR-0214](ADR-0214-selection-area-text-runs.md) (the runs selectable text publishes),
  [ADR-0226](ADR-0226-semantics-reading-order-and-sibling-barriers.md) (reading order by key),
  [ADR-0224](ADR-0224-geometry-aware-semantics-child-selection.md) (a parent says which children
  the semantics walk visits),
  [ADR-0313](ADR-0313-a-generational-slot-never-mints-an-id-twice.md) (an id is minted once),
  [ADR-0097](ADR-0097-no-process-global-state-gate.md) (a private id counter is a `static` a
  crate may hold)
- **Sources:** `flutter/flutter@493b58a7` (3.50.3; `paragraph.dart`, `editable.dart`,
  `text_painter.dart`, `widget_span.dart` and `editable_text.dart` are under
  `packages/flutter/lib/src/` in `rendering/`, `painting/` and `widgets/`),
  `androidx/androidx@a6cc50a3`, `DioxusLabs/blitz@984c8fff`, `linebender/xilem@1b91b693`, and
  Parley 0.14.0 as published on crates.io, the version `Cargo.toml:556` pins, with its
  `CHANGELOG.md`; each cited inline with its path and lines. Code on `main` is cited as
  `path:line` at `9f2727c09`

## Context and problem statement

Text on `main` holds no box. An icon in a sentence, a mention in a message and a chip in a
recipient field each need a widget that sits on a line of text, breaks with it and counts as one
position in it. The span types name a placeholder, and nothing lays one out:

| Fact on `main` | Evidence |
|---|---|
| A span's children are text spans, so a placeholder can only be the root of a tree | `InlineSpan` is `Text` or `Placeholder` (`crates/flui-painting/src/typography/text_spans.rs:20`), and `TextSpan.children` is `Vec<TextSpan>` (`:279`) |
| A placeholder states its own width and height, and no type carries a measured box to the shaper | `PlaceholderSpan` (`text_spans.rs:489`); `PlaceholderDimensions` (`:571`) has no reader outside its file and one line in `crates/flui-painting/src/typography/README.md:14` |
| A placeholder is shaped as the glyph of U+FFFC | `for_each_authored` (`crates/flui-painting/src/text_painter/measure.rs:572`), whose documentation says the caller tracks positions separately (`:489`) |
| The shaper is given no box and skips one it meets | `ParagraphSpec` has spans, sizes and widths and no boxes (`crates/flui-painting/src/parley_text/shape.rs:37`); the display walk passes over `PositionedLayoutItem::InlineBox` (`parley_text/shape/display.rs:50`) |
| A laid-out paragraph is kept under a key that names every field of its spec | `ShapeKey::of` destructures `ParagraphSpec` with no rest pattern (`parley_text/shape_cache.rs:250`) |
| A layout dropped for a new width is broken into lines again, not shaped again | `relayout_measured` (`shape.rs:919`, the break at `:942`) |
| Truncation cuts the text at one byte offset | `kept_text` (`shape.rs:948`, `:955`, `:960`) |
| Both text objects are leaves | `RenderParagraph` (`crates/flui-objects/src/text/paragraph.rs:741`, and its module documentation at `:19`), `RenderEditable` (`crates/flui-objects/src/text/editable.rs:791`) |
| A paragraph's spoken label reads a placeholder as U+FFFC | `SemanticsPieces::of` (`text_spans.rs:164`) |
| `RichText` holds a span and no child, and `Text::rich` takes a `TextSpan` | `crates/flui-widgets/src/text/rich_text.rs:51` and `:242`, `crates/flui-widgets/src/text/text.rs:109` |
| A field's text is a `String` with nine write sites in its controller | `ControllerInner.text` (`crates/flui-widgets/src/text/controller.rs:107`), written at `:59`, `:530`, `:549`, `:579`, `:625`, `:656`, `:922`, `:947` and `:1041` |
| An input session edits a copy of that text by range and writes the whole copy back | `Doc` (`crates/flui-widgets/src/text/text_store.rs:110`), `Doc::replace` (`:193`), the session's copy (`:593`), `write_back` (`:613`) and `SessionWrite` (`controller.rs:129`) |
| An application edit drops a session that opened before it | `ControllerInner.generation` (`controller.rs:120`), `write_session` (`:1030`) |
| The caret, the mask and every published position step by one grapheme rule | `flui_painting::text_boundaries` (`crates/flui-painting/src/text_boundaries.rs:1`), which `controller.rs:11`, `editable_text/obscuring.rs:10`, `parley_text/caret.rs` and the selection area read |
| The workspace is on Parley 0.14.0 | `Cargo.toml:556` |

Flutter gives a span a widget (`WidgetSpan`) and lays its render object out inside the
paragraph. Its record, read at 3.50.3:

| Behaviour | Evidence |
|---|---|
| The children are the widgets found by a walk of the span tree, in preorder, and each is wrapped in a parent data widget that copies its span and in a semantics tag that carries its index | `WidgetSpan.extractFromInlineSpan` (`widget_span.dart:96`, the tag at `:118`) |
| A child is laid out under `BoxConstraints(maxWidth: maxWidth)`, and its baseline is asked only for `PlaceholderAlignment.baseline` | `layoutInlineChildren` (`paragraph.dart:195`), `_layoutChild` (`:147`) |
| The painter is handed one `PlaceholderDimensions` per placeholder, which copies the span's alignment and baseline; another count is an assertion, and a layout without them ignores the placeholders | `setPlaceholderDimensions` (`text_painter.dart:1112`), `_layoutChild` (`paragraph.dart:157`) |
| New dimensions discard the layout, and the next one builds the paragraph again | `markNeedsLayout` (`text_painter.dart:810`, called at `:1127`), `_createParagraph` (`:1250`) |
| The boxes come back as a list that may be shorter than the children. It is zipped with them, and the rest get a null offset | `positionInlineChildren` (`paragraph.dart:220`), `TextParentData.offset` (`:86`) |
| Paint and hit testing stop at the first child whose offset is null | `paintInlineChildren` (`paragraph.dart:277`), `hitTestInlineChildren` (`:295`) |
| Semantics matches children to placeholders by counting tagged nodes and asserts that the counts agree | `paragraph.dart:1286`, `:1373`, `:1470` |
| A child is laid out at the width divided by a scale and painted under that scale, the text scaler's factor at the span's font size | `widget_span.dart:113`, `_RenderScaledInlineWidget` (`:328`, `:417`, `:423`) |
| A field's value is a string, and its spans come from a method the application may override with any text | `TextEditingController.buildTextSpan` (`editable_text.dart:314`, called at `:6152`); the children are extracted from that tree (`:6203`) |
| An obscured field builds a plain span of obscuring characters and asks the controller for nothing | `editable_text.dart:6087` |

Its tracker records what those shapes cost: a placeholder cut by `maxLines` leaves the loops
indexing past the boxes (#35869), semantics assembly fails when a child publishes no node
(#69787), the label reads the replacement character and puts the widget's text last (#111931),
boxes are not moved by justification (#50009) or overlap in right-to-left text (#54400), the
scale is applied twice to text inside the child (#126962, open), the painter asserts unless the
caller measured the placeholders (#49883, open), and in a field the caret, its height, two
leading spans and the selection over a span each failed (#30688) while a span that stands for
several characters of the value puts the caret and backspace in the wrong place (#107432, open).

Other current work:

| Project | What it does | Evidence |
|---|---|---|
| Parley 0.13.0 and 0.14.0 | An inline box is an atomic inline. It is one U+FFFC in the text and a cluster of its own, ordered as a neutral character in bidirectional text; the caret stands on either side of it and a selection covers it exactly when it covers its character. Its `id` is copied to the placed box. Its size is edited in a built layout and applies when the lines are broken again. A box whose index is not a U+FFFC, or two boxes on one, panic when the layout is built, and a U+FFFC with no box is ordinary text | `InlineBox` (`parley-0.14.0/src/inline_box.rs:15`, the rules at `:21` to `:25`), `PositionedInlineBox` (`src/layout/line.rs:237`), the placement of a box inside its run with the justification gap before it (`line.rs:386`), `Layout::edit_inline_box` (`src/layout/layout.rs:179`), the panics (`src/builder.rs:96`); `CHANGELOG.md`, 0.13.0 and 0.14.0 |
| Blitz | Builds its inline layout once with empty boxes, sets each box's measured size with `edit_inline_box`, breaks the lines and reads each placed box by its `id` | `packages/blitz-dom/src/layout/inline/build.rs:215`, `layout.rs:563` and `:1141` |
| Compose | A string id is appended to the text with an alternate text, and a map from id to content is passed beside it. An id the map does not hold shows the alternate text. The placeholder's size is authored in `sp` or `em`, and the child is measured to it. The placed rectangles are a list with `null` for an ellipsized placeholder | `appendInlineContent` (`compose/foundation/foundation/src/commonMain/kotlin/androidx/compose/foundation/text/InlineTextContent.kt:48`), `Placeholder` (`compose/ui/ui-text/src/commonMain/kotlin/androidx/compose/ui/text/Placeholder.kt:38`), `BasicText.kt:749` |
| Masonry and Xilem | No inline elements in text: the workspace does not name Parley's `InlineBox` | a search of `linebender/xilem@1b91b693` |
| Editors on the web | A document is a tree, and an atomic inline node counts as one position; the platform's own editing surface holds a replaced element or a non-editable island in editable content | the [ProseMirror guide](https://prosemirror.net/docs/guide/), "Indexing"; [CSS Display 3](https://www.w3.org/TR/css-display-3/), "atomic inline" |

Which shape ties a child to its place in a paragraph, who measures it and when, and what does a
field's value hold so that no edit, from the controller or from an input method, can separate a
chip from its position?

## Decision drivers

- One offset space. The text model, the shaper, the platform's input method and assistive
  technology count the same positions. Parley requires one U+FFFC per box since 0.13.0, and a
  U+FFFC is one scalar, one UTF-16 unit and three UTF-8 bytes.
- Two lists that a reader zips are where Flutter's defects come from: the boxes against the
  children, the nodes against the placeholders, the span's text against the value's.
- A span tree is rebuilt on every build, so an identity stored in it either changes each build
  or needs a second owner that remembers it.
- In a field an ordinal is not an identity: after a deletion the n-th placeholder is another
  chip.
- What an input method wrote is what the store holds. A store that alters the text it was
  handed leaves the platform's copy of the document out of step with its own, and every later
  offset is wrong.
- `flui-painting` is below `flui-view` and cannot hold a view.
- Text sizing is not one factor (ADR-0183), so there is no scale to give a child.
- The frame path is synchronous, and the only code a paragraph's layout runs that it does not
  own is its children's layout.
- A child that changes its size must not cost a shaping of the text around it.

## Considered options

1. Span children are inline spans; a measured placeholder is the paragraph's child at its
   ordinal and a Parley inline box whose size is edited in place; a field's value is one type
   holding the text and a list of placeholder positions with their ids, changed by a range
   replace and an insert.
2. Flutter's form: the widget inside the span, the children extracted by a walk, the
   dimensions and the boxes as lists zipped at each reader, a nullable offset per child, and a
   field whose value is a string beside spans the application builds.
3. An id in the span and a map of children beside the text, Compose's form.
4. A span tree of the widget layer that holds views and is lowered to the painting tree.
5. Sizes authored in the span only, the child fitted to them.
6. In a field, ordinals alone, with U+FFFC removed from whatever an edit writes.
7. In a field, one id for each U+FFFC of the text in order, with U+FFFC removed from incoming
   text.
8. The value holds the text a placeholder stands for, and a map between the value's offsets
   and the paragraph's.
9. The value is a document tree with atomic nodes.
10. The widget layer flows text runs and widgets itself.

## Decision

Chosen option: 1, because both lists a reader needs have one entry per placeholder by
construction, because the shaper Parley 0.14.0 ships already treats a box as one position that
moves with its line, and because a value that keys its placeholders by position never has to
change text it was handed. §9 takes the range replace and the one type from the value option 7
describes and refuses its count rule.

### Targets

| Target | Bar | Held by |
|---|---|---|
| A child that changes its size between two layouts of the same text | 0 shapings, one line break (Flutter builds the paragraph again; Blitz edits the box) | `a_changed_placeholder_size_breaks_lines_again_without_shaping`, over `flui_painting::testing::text_context_shapings` |
| A paragraph with no placeholder | the layouts, snapshots and heap counts of `main` | `text_without_placeholders_shapes_as_before`; the scenarios of `flui-widgets`' `tests/perf.rs`, which count `paragraphs_shaped`, with unchanged baselines |
| A layout of a paragraph with children | each child laid out once, and its baseline asked only under `PlaceholderAlignment::Baseline` | `harness_paragraph_lays_each_inline_child_out_once` |
| A placeholder in the text | one position: one scalar, one UTF-16 unit, one grapheme, one caret stop, one deletion | `a_placeholder_takes_one_text_position`, `a_placeholder_is_a_grapheme_and_a_word_of_its_own`, `harness_editable_backspace_removes_an_inline_child_whole` |
| An edit of a value that holds no placeholder | the allocations of `String::replace_range` | `an_edit_of_a_value_without_placeholders_allocates_as_a_string_does`, under `CountingAllocator` |
| The placeholder at an offset of a value with k placeholders | O(log k) | the sorted list of §9; `an_editing_text_keeps_its_placeholders_through_every_replace` holds the order |
| What an application writes | `text.widget(Chip::new("Ada"))` inside the span it styles, and `controller.insert_placeholder()` for a chip in a field; no list to keep in step | `a_widget_nested_in_a_styled_span_is_laid_out_in_the_text`, `a_field_builds_one_inline_child_per_placeholder_in_its_value` |

### §1 A span's children are inline spans, and a placeholder states who sizes its box

```rust
// crates/flui-painting/src/typography/text_spans.rs
pub struct TextSpan {
    pub children: Vec<InlineSpan>,
    // text, style, semantics_label, mouse_cursor and link as they are
}

/// Who gives a placeholder its box.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PlaceholderSize {
    /// The span states it. `baseline_offset` is the distance from the box's top to its
    /// baseline; `None` is the bottom edge.
    Fixed { width: f64, height: f64, baseline_offset: Option<f64> },
    /// The owner of the paragraph's children measures it at layout (§4).
    Measured,
}

pub struct PlaceholderSpan {
    pub size: PlaceholderSize,
    pub alignment: PlaceholderAlignment,
    /// The baseline a baseline alignment reads.
    pub baseline: TextBaseline,
}

/// What the owner of a measured placeholder's box measured, and nothing the span states.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlaceholderDimensions {
    pub width: f64,
    pub height: f64,
    pub baseline_offset: Option<f64>,
}
```

`PlaceholderSpan` keeps `PartialEq` and its `serde` form, since it holds no identity and no
view. Its `width`, `height` and `baseline_offset` (`text_spans.rs:489`) move into
`PlaceholderSize::Fixed`: a measured box takes all three from its child. `PlaceholderDimensions`
loses the `alignment` and `baseline` it copies today (`text_spans.rs:577`): the span is their
one source, where Flutter copies both into each dimension. `baseline` loses its `Option`
(`text_spans.rs:497`): only the three baseline alignments read it, and Flutter asserts that it
is set for them (`widget_span.dart:82`). `PlaceholderSize` is closed, with the
reason `InlineSpan` gives for its own closure (`text_spans.rs:16`). Every constructor and walker
of the tree in the workspace moves in the change that changes the child type.

A U+FFFC that a `TextSpan`'s own text holds is ordinary text, shaped with the font's glyph for
it. A placeholder is a `PlaceholderSpan` node and nothing else.

### §2 A measured placeholder belongs to the child at its ordinal

```rust
/// The place of a measured placeholder among the measured placeholders of a span tree, in
/// document order: a span before its children, the children in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PlaceholderOrdinal(u32);

impl InlineSpan {
    /// How many measured placeholders the tree holds.
    pub fn measured_placeholders(&self) -> usize;
}
```

The n-th measured placeholder of the tree belongs to the paragraph's n-th child. The ordinal is
derived by the one walk that flattens the tree for a measurement (`for_each_authored`,
`measure.rs:546`) and is stored nowhere, so it has no lifetime: a span tree rebuilt each build
names the same children, and a child's state follows ordinary reconciliation, by its key or its
place among the children. A fixed placeholder has no ordinal and no child.

### §3 A placeholder is one position in the text and one inline box to the shaper

The flattening walk writes one U+FFFC for each placeholder and records, in the same step, the
byte offset it wrote it at, the placeholder's size form and alignment, and its ordinal if it is
measured. `ParagraphSpec` gains the list, and with it `ShapeKey` does, since `ShapeKey::of`
does not compile until it names the field:

```rust
// crates/flui-painting/src/parley_text/shape.rs
pub struct ParagraphSpec<'a> {
    /// The boxes the text holds, in text order: each one's byte offset in the spans' joined
    /// text, its size, its baseline and its alignment.
    pub inline_boxes: &'a [InlineBoxSpec],
    // the fields of today
}
```

Each entry is passed to Parley as an `InlineBox` whose `index` is the recorded offset and whose
`id` is the entry's index in the list. The placed box is read back by that `id`
(`PositionedInlineBox::id`), never by counting the boxes seen. A placeholder is not shaped as a
glyph. Offsets, selection and published runs keep one position for it.

| `PlaceholderAlignment` | The box against its span |
|---|---|
| `Baseline` | the child's baseline on the span's baseline; a child that reports none sits with its bottom edge on it |
| `AboveBaseline` | bottom edge on the baseline |
| `BelowBaseline` | top edge on the baseline |
| `Top` | top edge at the top of the span's ascent (Parley's `VerticalAlign::TEXT_TOP`) |
| `Bottom` | bottom edge at the bottom of the span's descent (`TEXT_BOTTOM`) |
| `Middle` | the box's middle on the middle of the span's ascent and descent |

The six are Flutter's (`engine/src/flutter/lib/ui/text.dart:2843`). That file documents
`middle` as the middle of the placeholder on "the middle of the text", which this decision
takes as the middle of the span's ascent and descent. It is set through the box's baseline and
a shift read from the span's font metrics. Parley's own `MIDDLE` is the CSS one, the baseline
raised by
half the x-height, and is not used; `PlaceholderAlignment` is `#[non_exhaustive]`
(`text_spans.rs:647`), so a line-relative or CSS variant can join it.

The rectangles are the ones Parley answers after bidirectional reordering, alignment and
justification: a box is a cluster of its run, placed at the run's running offset with the
justification gap before it (`line.rs:386`).

A box cut by `max_lines` or an ellipsis is one whose offset is at or past `kept_text`. When an
ellipsis replaces the end of the last kept line, the kept prefix is shaped again with the boxes
before the cut.

A layout dropped because a placeholder's dimensions changed is treated as one dropped for a new
width: when it still holds the whole text, each changed box is set with `edit_inline_box` and
the lines are broken again (`relayout_measured`). The text is shaped again only when the spans
changed.

### §4 The painter takes the boxes with each measurement and answers one rectangle for each

```rust
// crates/flui-painting/src/text_painter/measurement.rs
impl<'a> TextMeasurement<'a> {
    /// The boxes of the measured placeholders, in ordinal order. Unset, none.
    #[must_use]
    pub fn placeholders(self, dimensions: &'a [PlaceholderDimensions]) -> Self;
}

impl TextPainter {
    /// Where the committed layout put the measured placeholder at `ordinal`: `None` for one
    /// the layout cut, and for an ordinal the text does not hold.
    pub fn placeholder_rect(&self, ordinal: PlaceholderOrdinal) -> Option<Rect>;
    /// One entry per measured placeholder of the committed layout, in ordinal order.
    pub fn placeholder_rects(&self) -> &[Option<Rect>];
}

// crates/flui-painting/src/text_layout/error.rs
pub enum TextLayoutError {
    /// The measurement was given another number of boxes than the text has measured
    /// placeholders.
    PlaceholderCount { measured: usize, supplied: usize },
    /// A box whose width, height or baseline is negative, not finite or outside `f32`.
    InvalidPlaceholderSize { width: f64, height: f64 },
    // the variants of today
}
```

The boxes are an input of one measurement, beside the context and the sizing a
`TextMeasurement` already combines, so a dry probe and an intrinsic probe pass their own and
the painter keeps no setter. `layout`, `dry_size`, `dry_baseline`, the intrinsic widths and
`intrinsic_height` read them. The committed layout's key holds the boxes it was laid out with,
which is how a later layout knows they changed.

The count is checked once, here, for both text objects. A measurement whose slice has another
length than the tree's measured placeholders is `TextLayoutError::PlaceholderCount`, which
reaches the pipeline as `RenderError::TextLayout` (`crates/flui-rendering/src/error.rs:121`).
The painter never asserts and never lays the text out with the placeholders left out.
`validate_request` (`shape.rs:776`) also checks that each box's offset is a U+FFFC of the joined
text and that no two share one, so Parley's two panics cannot be reached.

`placeholder_rects` has one entry per measured placeholder, present or `None`. A child is
found at its own ordinal whatever was cut or fixed before it.

### §5 The paragraph measures its children, places them and keeps one record of what it shows

`RenderParagraph` and `RenderEditable` take `Arity = Variable`, with the box offset as parent
data. One `perform_layout`:

1. Each child is laid out once under loose constraints: its width from zero to the width the
   lines break at, which is unbounded when the text does not wrap, and its height unbounded.
2. Its baseline is read only when its placeholder aligns by `Baseline`.
3. The text is laid out with those dimensions (§4).
4. Each child whose ordinal has a rectangle is placed at it.

What the pass decided is one record of the `shown` module
(`crates/flui-objects/src/shown.rs:1`), under that module's contract: one writer, on every
exit; no answer from a stand-in size; readers that delegate. A child whose placeholder was cut
is laid out and absent: not painted, not hit, not published. There is no nullable offset in
parent data and no loop that stops at the first child without one.

- **Paint.** The selection behind the glyphs, the text, the shown children in ordinal order,
  then the highlight of each selected placeholder over its child, so a child that paints a
  background does not hide the selection.
- **Hit test.** The shown children from the last to the first, each inside its rectangle, then
  the paragraph's own answer (`paragraph.rs:892`). A child inside a link span is hit first, and
  the paragraph still routes the link, since the placeholder's position is in the link's run.
- **Intrinsics and dry layout.** Children are measured dry. The intrinsic widths pass each
  child's intrinsic width as its box, and the intrinsic height for a width is the height of the
  text laid out at that width with the children's dry sizes, over every line.
- **A child's size changes.** The child is not a relayout boundary of the paragraph, which
  uses its size, so the paragraph lays out again: the other children keep their layouts under
  unchanged constraints, and the text breaks its lines again without shaping (§3). Whether
  the relayout goes further up is the ordinary rule of the paragraph's own constraints.

### §6 Children are read where they stand

A paragraph that shows a child reads by regions, as one with routed links does
(`paragraph.rs:933`): each stretch of text between two placeholders is a region, and each
Stretches and children take the order of their positions in the text, by ADR-0226's
reading-order key.
`InlineSpan::to_semantics_text` yields nothing for a placeholder, where it yields U+FFFC today
(`text_spans.rs:164`), so no label holds the replacement character. The runs a selectable
paragraph publishes (ADR-0214) keep one position for each placeholder. A selection across a
placeholder includes it, and the text copied from a selection area leaves it out.

### §7 An inline child is not scaled

An inline child reads the ambient text sizing itself, as any widget does. The paragraph applies
no factor to it, and text inside it is sized once. An opt-in wrapper that scales its child for
one font size is not built until an application asks for it.

### §8 A span and the children its placeholders stand for are built together

```rust
// crates/flui-widgets/src/text/inline_content.rs
/// A span tree with the child of each of its measured placeholders, in ordinal order.
pub struct InlineContent { /* span: InlineSpan, children: Vec<BoxedView>: private */ }

impl From<TextSpan> for InlineContent { /* no children */ }
impl From<InlineSpan> for InlineContent { /* no children */ }

pub struct InlineContentBuilder { /* private */ }

impl InlineContentBuilder {
    pub fn new() -> Self;
    /// Appends text in the current style.
    pub fn text(&mut self, text: impl Into<String>) -> &mut Self;
    /// Appends a span and its subtree as authored.
    pub fn span(&mut self, span: TextSpan) -> &mut Self;
    /// Appends a measured placeholder and the child that fills it.
    pub fn widget(&mut self, child: impl IntoView) -> &mut Self;
    pub fn widget_aligned(
        &mut self,
        alignment: PlaceholderAlignment,
        baseline: TextBaseline,
        child: impl IntoView,
    ) -> &mut Self;
    /// Appends what `fill` appends as the children of a span with `style`.
    pub fn styled(&mut self, style: TextStyle, fill: impl FnOnce(&mut Self)) -> &mut Self;
    pub fn build(self) -> InlineContent;
}
```

`Text::rich` and `RichText::new` take `impl Into<InlineContent>`, so a call that passes a
`TextSpan` compiles as it does today. `widget` emits the placeholder and appends the child in
one call, so the two counts agree for everything the builder makes; §4's error is for a span
tree made by hand that holds a measured placeholder and is given no child. `RichText` visits
its children as child views (`RenderView::visit_child_views`); with none it mounts as today.
`InlineSpan` stays in `flui-painting` and holds no view.

### §9 The editing value is the text and its placeholders, changed by two methods

```rust
// crates/flui-widgets/src/text/editing_text.rs
/// A placeholder of an editing value. Minted once, by `insert_placeholder`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PlaceholderId(NonZeroU64);

/// A field's text and the placeholders it holds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EditingText { /* text: String, placeholders: Vec<(usize, PlaceholderId)>: private */ }

impl From<String> for EditingText { /* no placeholder */ }
impl From<&str> for EditingText { /* no placeholder */ }

impl EditingText {
    pub fn as_str(&self) -> &str;
    /// Replaces the bytes of `range` with `text`.
    pub fn replace(&mut self, range: Range<usize>, text: &str) -> Result<(), EditRangeError>;
    /// Writes one U+FFFC at `at` and records a new id for it.
    pub fn insert_placeholder(&mut self, at: usize) -> Result<PlaceholderId, InsertPlaceholderError>;
    pub fn placeholder_at(&self, byte: usize) -> Option<PlaceholderId>;
    /// Each placeholder's byte offset and id, in text order.
    pub fn placeholders(&self) -> impl ExactSizeIterator<Item = (usize, PlaceholderId)> + '_;
    /// The text cut at each placeholder.
    pub fn segments(&self) -> impl Iterator<Item = EditingSegment<'_>> + '_;
    /// The text of `range` with each placeholder's character left out.
    pub fn text_without_placeholders(&self, range: Range<usize>) -> Result<String, EditRangeError>;
}

pub enum EditingSegment<'a> { Text(&'a str), Placeholder(PlaceholderId) }
```

The invariant: the list is sorted by offset with no offset twice, and each offset is the byte
offset of a U+FFFC of the text. The two methods are the only writers, and the fields are
private.

- `replace` removes the entries whose offset lies in the range and shifts each later one by
  the change in length. It adds none: a U+FFFC in `text` is ordinary text, as in a span (§1).
  It never changes the text it is given. An offset outside the text or inside a character is
  `EditRangeError`, not a clamp and not a panic.
- `insert_placeholder` is the one way a placeholder enters a value. Its id comes from a mint
  private to the module, `static NEXT_PLACEHOLDER: AtomicIdMint<NonZeroU64>`, the form
  `crates/flui-interaction/src/focus/focus_scope.rs:30` uses; an exhausted mint is a typed
  error and the value is unchanged. No method joins two values, so the ids of one value are
  distinct, and a value moved to another controller, restored from a snapshot or built before
  its controller keeps its ids.
- A value made from a string has no placeholder.

A position list is chosen over one id for each U+FFFC of the text in order. With the count rule
every U+FFFC must be a placeholder, so one that a paste, an input method or `set_text` brings
has to be removed from the incoming text: the store then holds another text than the platform
sent, and `set_text(x)` is followed by a text that is not `x`. With positions nothing is
removed, a foreign U+FFFC is a character like any other, and the rule is the one a paragraph
has in §1.

`text_boundaries` (`crates/flui-painting/src/text_boundaries.rs`) answers a U+FFFC as a grapheme
and a word of its own, with a boundary on each side whatever follows it. UAX #29 joins a
following combining mark to it (GB9), which would let the caret skip a chip and a backspace take
a chip with an accent. The rule is in the one module every caret, mask and published position
reads, so no caller holds it.

### §10 Every holder of a field's text is that type

`ControllerInner.text` (`controller.rs:107`) becomes `value: EditingText`, and its nine write
sites become calls of `replace`. `SessionWrite.text` (`:130`) and `Doc.text`
(`text_store.rs:111`) are the same type, so a session's working copy, the `original` it is
compared with (`:590`), the record of what was last reported (`:226`) and the snapshot a
publication freezes (`:122`) hold text and ids together, and `Doc`'s derived equality compares
both. A session's edits already arrive as range replacements (`Doc::replace`, `:193`): each
becomes one `EditingText::replace`, so a placeholder outside the range keeps its id through the
session and through the write-back, and one inside it is gone. No path writes a whole string
over a value that has placeholders except `set_text`, which is a `replace` of the whole range.
`set_text` with the text the value already holds stays the no-op it is (`controller.rs:575`).

```rust
impl TextEditingController {
    pub fn with_value(value: EditingText) -> Self;
    /// A snapshot of the value.
    pub fn value(&self) -> EditingText;
    pub fn set_value(&self, value: EditingText);
    /// Replaces the selection with a new placeholder and leaves the caret after it.
    pub fn insert_placeholder(&self) -> Result<PlaceholderId, InsertPlaceholderError>;
}
```

`insert_placeholder` and `set_value` are application edits: each ends the composition and
advances the generation (`app_edit`, `controller.rs:1060`), so a session that opened before
one is dropped by `write_session` as for any other application edit. `text()` and
`committed_text()` keep returning the text with its U+FFFC characters, and identity is read
from `value()`, never by counting characters in a string.

The composition's origin (`ComposingState.origin`, `controller.rs:173`; `Doc.origin`,
`text_store.rs:117`; the ledger's removed text,
`crates/flui-interaction/src/text_input/composition_ledger.rs:76`) stays a `String`. It is read
to build the committed text and holds no id. A placeholder inside a range an input method
replaces is gone at that write, inside a composition or not, and a cancelled composition that
writes the old text back writes characters.

A platform reads the text with one U+FFFC for each placeholder, which is the character each
platform's own text model gives an embedded object (TSF's `TS_CHAR_EMBEDDED`, AppKit's
attachment character). An obscured field stays protected (ADR-0090).

### §11 The field builds its spans from the value

The field snapshots `value()`, then walks its `segments`: a text segment becomes a span, and
for a placeholder it asks the inline-child builder for the child of that `PlaceholderId` and
keys the child by the id, so a chip keeps its state when another is deleted before it.

```rust
impl EditableText {
    /// The child of each placeholder of the value.
    pub fn inline_child(self, build: impl Fn(PlaceholderId) -> BoxedView + 'static) -> Self;
}
```

- The application supplies no second text, so a span tree whose text differs from the value
  cannot be made.
- The builder is application code. It runs in the field's `build`, after the snapshot, with no
  borrow of the controller held (`with_inner` runs its closure under the borrow,
  `controller.rs:1018`, and is not used for it).
- A field with no builder shapes a placeholder's character as text, as `main` does.
- An obscured field masks the value one obscuring character for each grapheme (`obscure`,
  `editable_text/obscuring.rs:54`), a placeholder included, hands the render object that text
  and no placeholder, and does not call the builder. Offsets count the same positions as in the
  field shown plain.
- The caret stands before or after a placeholder and never inside it; beside one it takes the
  line's height, and it can stand after one that ends the text. Backspace removes one whole.
- Copy writes `text_without_placeholders` of the selection (`editable_text/clipboard.rs:108`
  reads `selected_text` today), and cut is that copy and a `replace` of the range. Paste and a
  primary-selection paste are a `replace` with the clipboard's text, in which a U+FFFC is a
  character.
- A controller that turns typed text into chips, what a chip writes to the clipboard and a
  list of an application's own that follows deletions are catalog work on top of this value.

### §12 Failure paths

- **Another number of children than measured placeholders.** `TextLayoutError::PlaceholderCount`
  from the measurement (§4). The paragraph's layout fails, its record stays as `begin` left
  it, and no child is shown until a layout succeeds.
- **A child whose layout failed** hands the paragraph a stand-in size. The pass commits no
  record, by the `shown` contract (`shown.rs:27`), and the paragraph lays out again in the
  frame the child recovers in.
- **A box that is negative, not finite or outside `f32`** is
  `TextLayoutError::InvalidPlaceholderSize` before the shaper sees it. No rectangle that is not
  finite is published.
- **Parley's panics** on a box off a U+FFFC or two on one are behind `validate_request` (§4).
- **The mint is exhausted.** `insert_placeholder` returns the error and the value is as it was.
- **The builder panics.** It is a build of the field's subtree and is contained as one. The
  value is not borrowed and is unchanged.
- **The builder edits the controller.** The edit is an application edit after the snapshot:
  listeners hear it and the field builds again from the new value.
- **A session that ends after an application edit** is dropped whole by its generation, with
  the placeholders it would have removed still in the value.
- **A placeholder removed while its child holds focus or a pointer.** The child unmounts with
  its key on the build that follows the edit, as any removed child does.

### State and its owners

| State | Its one owner | Every copy on `main` | What each copy becomes |
|---|---|---|---|
| The span tree | The widget that authored it (`RichText.text`, `rich_text.rs:51`), which hands the paragraph's painter the same `Arc` (`TextPainter.text`, `crates/flui-painting/src/text_painter.rs:86`) | The flattened text and merged styles of one measurement (`ResolvedText.spans`, `measure.rs:454`); the shaped text and span records (`Shaping`, `shape_cache.rs:99`); the kept paragraph's key (`ShapeKey`, `:228`); the paragraph's link and cursor runs and its plain text (`paragraph.rs:67`, `:91`); the editable's plain text (`editable.rs:75`) | Each stays written by the one path that writes it today, `set_text` or the measurement walk, and that walk now also yields the placeholders. None is written by a second path |
| The placeholder list | The span tree: the list is derived by the flattening walk for each measurement | None: a placeholder is the root or absent, and its size is a field of the span | `ParagraphSpec.inline_boxes`, the `ShapeKey` built from it, and Parley's own list in the layout, each made from the walk's result in one measurement |
| The child list | The element of `RichText` or of the field's view, which reconciles the children | None: both objects are leaves | `InlineContent`'s children, built with the span (§8) or from the value (§11); the render children, in ordinal order; the record of what the last layout showed (§5), whose one writer is `perform_layout` |
| A child's box | The child's layout | None | One `PlaceholderDimensions`, read from the child in each layout and passed to the measurement; the committed layout's key holds the boxes it was laid out with. The render object keeps no list of its own |
| The editing value | `ControllerInner` | `SessionWrite.text` (`controller.rs:130`); `Doc.text` in a session's working copy and its `original` (`text_store.rs:111`, `:593`, `:590`); the last reported document (`:226`); a publication's snapshot (`:122`); the `String` `text()` returns (`controller.rs:401`); the field view's text (`editable_text/field_view.rs:30`); the masked text (`obscuring.rs:54`); the editable's plain text (`editable.rs:75`); the composition's origin (`controller.rs:173`, `text_store.rs:117`, `composition_ledger.rs:76`); the platform's own document | The first four are `EditingText` (§10). The next four are text for display, derived in each build from the snapshot of §11. The origins stay text and are never read for identity. The platform's document holds the characters, U+FFFC included, and no edit changes what it sent (§9) |
| The input session's mirror | `EditableTextStore.reported` (`text_store.rs:226`) | The working copy and the snapshot above | `Doc` holds an `EditingText`, and the comparison that decides a write-back (`:598`) sees a change of ids as a change |

### What acceptance changes in accepted records

No accepted record states a rule for inline boxes or for a placeholder in an editing value, so
accepting this one supersedes nothing. ADR-0416 §1 stands: a paragraph is still one Parley
layout, which now holds boxes. ADR-0090's `TextStoreEdit` keeps its methods and errors.

Accepting it adds one bullet for each of the three changes below under "Accepted ADR sections
not built yet" of [gaps.md](../gaps.md). The changes rewrite these records, which state what
`main` does today:

| Record | What it states | Rewritten by |
|---|---|---|
| `crates/flui-painting/src/typography/README.md:14` | lists `PlaceholderDimensions` with no account of what it carries | the painting change |
| `crates/flui-painting/src/text_painter/measure.rs:489` | "The shaper gives it a glyph; the caller tracks placeholder positions separately" | the painting change |
| `crates/flui-painting/ARCHITECTURE.md`, "Text" (`:139`) | a measurement's inputs are the context and the sizing | the painting change, which adds the boxes |
| `crates/flui-objects/src/text/paragraph.rs:19` and `:958` | inline children are out of scope; the label covers "the plain-text case" | the paragraph change |
| `crates/flui-objects/ARCHITECTURE.md`, "Spoken span labels preserve rendered text and child content" (`:131`) | the label retains a span's children; nothing on a placeholder | the paragraph change, with a "Mapping decisions" entry for the record of §5 |
| `crates/flui-widgets/src/text/rich_text.rs:17` | `RichText` lays out a tree of spans | the paragraph change |
| `AGENTS.md`, "Current forms" | no row for a widget inside text | the paragraph change adds one: `InlineContentBuilder::widget`, not a measured placeholder paired with children by hand; the field change adds `insert_placeholder` and `segments`, not a scan of a value for U+FFFC |
| `crates/flui-objects/src/text/editable.rs:1` | the editable is a single line of text with no children | the field change |
| `crates/flui-widgets/src/text/controller.rs:1` and `:97` | the controller owns a text buffer | the field change |
| `crates/flui-widgets/src/text/text_store.rs:107` | the document is the controller's fields in UTF-8 bytes | the field change |

### What each change builds

- **The painting change** builds §1 to §4 in `flui-painting`, with every call site of the old
  child type and of `PlaceholderSpan`'s fields in the workspace, and the grapheme rule of §9
  in `text_boundaries`. It carries this record as its pipeline decision.
- **The paragraph change** builds §5 to §8 for `RenderParagraph`, `RichText` and `Text::rich`.
- **The field change** builds §5 for `RenderEditable` and §9 to §11. It owes a run on each
  host's input method: composing and deleting beside a placeholder, and a reconversion over a
  selection that holds one, as rows of `crates/flui-native/platform-parity.toml`.

### Consequences

- Good, because the boxes and the children have one entry per placeholder, so no reader zips
  two lists of different lengths: Flutter's #35869 and #69787 have no place to happen.
- Good, because a field's spans are built from its value, so the two texts of #107432 are one.
- Good, because a child's size change breaks lines again and shapes nothing.
- Good, because the shaper, not a second pass of FLUI's, places a box under bidirectional
  reordering and justification.
- Good, because a store never changes text an input method wrote.
- Bad, because `TextSpan.children` and `PlaceholderSpan`'s fields change, and every constructor
  of either in the workspace moves in one change.
- Bad, because a U+FFFC pasted into a field shows as its font draws it. Removing it is a
  formatter's work, and the controller has none (`controller.rs:227`).
- Bad, because a chip that is cut and pasted, or removed by an input method's replacement and
  then written back, returns as a character. A clipboard format of the field's own, or an undo
  stack that restores values, is what brings it back with its id.
- Bad, because the mint of `PlaceholderId` is a process counter, so a test must not assert an
  id's number.
- Neutral, because `PlaceholderSize::Fixed` keeps a box with no child, which a paragraph
  reserves and nothing fills.

### Confirmation

- **The compiler.** `EditingText` has no public field, so no crate writes its text or its list
  outside `replace` and `insert_placeholder`. `PlaceholderId` has no public constructor.
  `TextSpan.children` is `Vec<InlineSpan>`, so a walker that reads only text spans does not
  compile. `ShapeKey::of` names every field of `ParagraphSpec`, so the boxes are in the key or
  the crate does not build. `PlaceholderSize` and `InlineSpan` are matched with no wildcard.
- **§1 to §4**, in `crates/flui-painting/tests/`: `a_placeholder_takes_one_text_position`,
  `a_nested_placeholder_reserves_its_box_on_the_line`,
  `an_object_replacement_character_in_a_spans_text_is_shaped_as_text`,
  `a_span_tree_rebuilt_with_the_same_shape_names_the_same_ordinals`,
  `a_measured_placeholder_after_a_fixed_one_is_found_at_its_own_ordinal`,
  `a_cut_placeholder_has_no_rect_and_the_ones_before_it_keep_theirs` (under `max_lines` and
  under an ellipsis), `every_placeholder_alignment_places_its_box_against_its_span` (one row
  for each of the six), `a_baseline_placeholder_sits_on_the_baseline`,
  `placeholders_in_right_to_left_text_are_ordered_with_their_runs`,
  `a_justified_line_moves_its_placeholders`,
  `a_painter_without_a_placeholders_dimensions_returns_an_error` (too few and too many, each
  naming both numbers), `a_placeholder_size_that_is_not_finite_is_refused`,
  `a_changed_placeholder_size_breaks_lines_again_without_shaping`,
  `a_paragraph_with_other_boxes_is_not_the_kept_one` and
  `text_without_placeholders_shapes_as_before`, whose existing snapshots do not change.
- **§9's grapheme rule**, in `crates/flui-painting/tests/text_boundaries.rs`:
  `a_placeholder_is_a_grapheme_and_a_word_of_its_own`, with a combining mark and a joiner after
  the character.
- **§5**, as harness rows in `crates/flui-objects/tests/`:
  `harness_paragraph_places_an_inline_child_on_its_line`,
  `harness_paragraph_aligns_an_inline_child_to_the_baseline`,
  `harness_paragraph_lays_each_inline_child_out_once`,
  `harness_paragraph_drops_a_truncated_inline_child_from_paint_hits_and_semantics`,
  `harness_paragraph_orders_inline_children_right_to_left_in_rtl`,
  `harness_paragraph_places_inline_children_in_mixed_direction_text`,
  `harness_paragraph_moves_an_inline_child_with_justified_text`,
  `harness_paragraph_intrinsics_include_inline_children` (one line, and wrapped),
  `harness_paragraph_refuses_children_that_differ_from_its_placeholders`,
  `harness_paragraph_shows_no_child_after_a_failed_layout`,
  `harness_paragraph_without_inline_children_lays_out_as_before`; and for the editable
  `harness_editable_steps_the_caret_over_an_inline_child`,
  `harness_editable_caret_beside_an_inline_child_has_the_line_height`,
  `harness_editable_caret_reaches_the_end_after_a_trailing_inline_child`,
  `harness_editable_steps_over_two_leading_inline_children`,
  `harness_editable_selection_shows_over_an_inline_child_with_a_background`,
  `harness_editable_backspace_removes_an_inline_child_whole` and
  `harness_editable_offsets_agree_beside_a_multi_unit_character`.
- **§6 to §8**, as modules of `crates/flui-widgets/tests/main.rs`:
  `a_widget_nested_in_a_styled_span_is_laid_out_in_the_text`,
  `a_selection_crosses_an_inline_widget_as_one_position`,
  `text_copied_across_an_inline_widget_leaves_it_out`,
  `text_inside_an_inline_widget_is_scaled_once`, `an_inline_widget_is_read_where_it_stands`,
  `an_inline_widget_without_semantics_leaves_the_others_nodes_in_place` and
  `an_inline_widget_keeps_its_state_when_the_text_around_it_changes`.
- **§9 to §11**, in `flui-widgets`: beside the type,
  `an_editing_text_keeps_its_placeholders_through_every_replace` (a table of ranges before,
  after, across and beside a placeholder, checking the invariant after each),
  `an_edit_of_a_value_without_placeholders_allocates_as_a_string_does` and
  `a_value_moved_to_another_controller_keeps_distinct_ids`; in `tests/`,
  `a_field_builds_one_inline_child_per_placeholder_in_its_value`,
  `pasting_an_object_replacement_character_adds_no_placeholder` (a paste, `set_text` and an
  input method's commit, one table: the character is text and the store holds what was sent),
  `composing_beside_a_chip_keeps_the_chip` (a composition started, updated and committed
  through the input session), `deleting_the_first_of_two_chips_keeps_the_seconds_state`,
  `an_edit_through_any_controller_method_keeps_text_and_placeholders_in_step` (the controller's
  write methods and a session write, one table),
  `a_session_that_ends_after_an_inserted_placeholder_is_dropped`,
  `copying_across_a_chip_leaves_it_out`,
  `the_inline_child_builder_runs_with_the_controller_released` (a builder that edits the
  controller) and `an_obscured_field_masks_a_placeholder_and_builds_no_child`.
- **Runs owed on devices** are the rows the field change adds to
  `crates/flui-native/platform-parity.toml`.

## Pros and cons of the options

### 1. Inline span children, a child at its ordinal, a Parley box edited in place, a value with a position list

- Good, because each list has one entry per placeholder, present or `None`.
- Good, because the ordinal is derived and has no lifetime, and the id lives where edits are.
- Good, because Parley 0.14.0 already places, reorders and justifies a box as a cluster.
- Good, because no text is altered on its way into a value.
- Bad, because the span types change for every caller.
- Bad, because a foreign U+FFFC in a field is visible.

### 2. Flutter's form

- Good, because it is the form the catalogs it inspired are written against.
- Bad, because the boxes, the children and the semantics nodes are three lists matched by
  position at each reader, and each of #35869, #69787 and #111931 is one of those matches.
- Bad, because a child's parent data, the dimensions and the span each hold the alignment.
- Bad, because new dimensions build the paragraph again.
- Bad, because a field's spans come from a method that may return any text (#107432).
- Bad, because `flui-painting` cannot hold the widget a `WidgetSpan` holds.

### 3. An id in the span and a map of children

- Good, because a child is named, not counted.
- Bad, because the tree is rebuilt each build: an id minted in it changes each build and costs
  every child its state, and an id that survives needs an owner outside the tree.
- Bad, because the text and the map are still two things an application keeps in step, and
  Compose answers an id the map lacks by showing the alternate text.
- Bad, because an id in a span has no honest equality or serialised form.

### 4. A span tree of the widget layer, lowered to the painting one

- Good, because the authoring form is a tree, as `TextSpan` is.
- Bad, because every field of `TextSpan` (style, link, cursor, label) is stated twice, and the
  next field added to one is missing from the other.

### 5. Sizes authored in the span only

- Good, because the text lays out with no child measured.
- Bad, because a chip's width is its label's, which only its layout knows. Compose's
  `Placeholder` needs the size in `sp` or `em` before the child exists.

### 6. Ordinals in a field, with U+FFFC removed from what an edit writes

- Good, because the value stays a string.
- Bad, because a session writes its whole text back, so removing the character there deletes
  the field's own placeholders on the first composition.
- Bad, because an ordinal names another chip after any deletion.

### 7. One id for each U+FFFC of the text, in order

- Good, because the list has no offsets to shift.
- Bad, because every U+FFFC must then be a placeholder, so a pasted or composed one is removed
  from the incoming text: the store holds another text than the platform's copy of the
  document, and every offset the platform sends after it is off by one.
- Bad, because `set_text(x)` leaves a text that is not `x`.
- Bad, because finding the placeholder at an offset counts the characters before it.
- Bad, because a field and a paragraph then treat the same character by two rules.

### 8. The value holds the replaced text, with a map of offsets

- Good, because the value reads as what the user means, a name where a mention stands.
- Bad, because there are two offset spaces and a map between them on every caret move, edit
  and platform query; #107432 is open on this shape.

### 9. A document tree with atomic nodes

- Good, because it is the model of the web's editors and extends to marks and blocks.
- Bad, because a platform's input method reads and writes a flat UTF-16 string by range, so
  the tree is flattened to the text of option 1 at the text store anyway, and the field has
  one style and no blocks to gain from the tree.

### 10. The widget layer flows runs and widgets

- Good, because no pipeline crate changes.
- Bad, because line breaking across runs, bidirectional reordering, justification and
  selection are lost or written a second time above the shaper.

## More information

- Parley: `InlineBox` and its rules (`parley-0.14.0/src/inline_box.rs:15`),
  `Layout::edit_inline_box` (`src/layout/layout.rs:179`), `PositionedInlineBox`
  (`src/layout/line.rs:237`), the box placed inside its run (`line.rs:386`), `VerticalAlign`
  (`src/style/mod.rs:186`). Its changelog, 0.13.0: boxes are U+FFFC characters and clusters,
  ordered as neutral characters, with the caret on both sides; 0.14.0: a box is always an
  atomic inline, and UAX #9 rule L1 is applied after line breaking.
- Not read: the threads of the Flutter issues named above.
  They are cited by number for the scenario each reports, and each test of
  "Confirmation" pins a behaviour of FLUI's, not a cause in Flutter. Also not read: the code of
  Flutter's engine that places a `middle` placeholder (§3 goes by the API's documentation), and
  the platform headers for the character an embedded object takes in §10.
- Not traced: how a paragraph gives a child's nodes and a text region an order between each
  other. `SemanticsRegions` has a list before the children and a list after them
  (`crates/flui-semantics/src/regions.rs:56`), and a configuration takes a sort key
  (`crates/flui-semantics/src/configuration.rs:1199`). If a parent cannot order a child's nodes
  among its regions, the paragraph change extends `SemanticsRegions`, in `flui-semantics`.
- Not run: `Middle` through Parley's shift, and a box under a justified right-to-left line.
  The rows of "Confirmation" settle both; a row that fails for a cause in Parley is reported
  upstream and listed in `docs/gaps.md`, not worked around with a second placement pass.
- Truncation on `main` cuts at one byte offset, so the placeholders a layout cuts are the last
  ones in text order. No reader of §5 relies on that: the list is indexed by ordinal.
- Revisit when the field gains an undo stack or a clipboard format of its own (a removed chip
  then has a value to return from), when the controller gains formatters (the place to remove
  a foreign U+FFFC), or when a paragraph needs a box the text flows around: Parley's
  `FloatedBox` is the form, and it is a second kind of box, not a placeholder.
