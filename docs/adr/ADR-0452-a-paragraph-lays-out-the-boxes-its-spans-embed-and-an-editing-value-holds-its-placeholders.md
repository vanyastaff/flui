# ADR-0452: A paragraph lays out the boxes its spans embed, and an editing value holds its placeholders

- **Status:** Implemented (2026-12-28)
- **Date:** 2026-12-25
- **Supersedes:** [ADR-0223](ADR-0223-authored-semantics-regions.md) for two clauses only,
  "`RenderBox` and `RenderSliver` expose before-child and after-child contributions" and the
  identity's "before/after namespace" (§6 adds a third list among the children and a third
  namespace);
  [ADR-0416](ADR-0416-text-shapes-per-ui-runtime-over-parley-and-crosses-the-display-list-as-neutral-runs.md)
  §6's clause that grapheme and word boundaries come from ICU4X's segmenters (§9 tailors them: a
  U+FFFC is a segment of its own);
  [ADR-0491](ADR-0491-the-lines-of-a-paragraph-at-a-width-are-added-up-from-its-shaping-and-placed-when-something-reads-them.md)
  §1's list of texts for which no table is made (§3 adds a text that holds an inline box);
  [ADR-0492](ADR-0492-a-long-text-is-laid-out-in-blocks-and-an-edit-lays-out-the-blocks-it-touches.md)
  for the consequence that a field does not need the placeholders a `TextPainter` keeps (§4)
- **Related:** [ADR-0575](ADR-0575-tab-visits-the-controls-in-the-order-the-screen-is-read.md) (§3: what is
  drawn among the children has rank 0),
  [ADR-0416](ADR-0416-text-shapes-per-ui-runtime-over-parley-and-crosses-the-display-list-as-neutral-runs.md)
  (§1: Parley lays a paragraph out once and that layout is the paragraph; §6: ICU4X is the one
  source of boundaries),
  [ADR-0491](ADR-0491-the-lines-of-a-paragraph-at-a-width-are-added-up-from-its-shaping-and-placed-when-something-reads-them.md)
  (a shaping is moved to another box without being shaped again, and no table of line ends is
  made for a text whose lines are not all as tall),
  [ADR-0503](ADR-0503-a-text-that-does-not-fit-hides-a-range-of-its-line-and-an-ellipsis-stands-in-its-place.md)
  (a cut paragraph holds the shaping of its whole text and hides a range of a line),
  [ADR-0533](ADR-0533-a-text-on-one-line-is-kept-as-its-glyphs-until-a-narrower-box-asks-of-it.md)
  (a text of one glyph run is kept as a label, and a kept line is read through one view),
  [ADR-0492](ADR-0492-a-long-text-is-laid-out-in-blocks-and-an-edit-lays-out-the-blocks-it-touches.md)
  (a field of many lines is laid out in blocks; §6: its text is one shared string) and
  [ADR-0485](ADR-0485-a-field-of-many-lines-is-the-one-field-given-its-lines-as-a-value-and-scrolls-inside-its-own-layout.md)
  (that field is the one field and scrolls inside its own layout),
  [ADR-0521](ADR-0521-a-render-object-writes-its-layout-once-and-a-question-about-its-size-runs-the-same-body.md)
  (§3: a child laid out and not placed is hidden; §8: the text family moves to that form),
  [ADR-0183](ADR-0183-explicit-numeric-text-sizing.md) (text sizing is not one linear factor),
  [ADR-0090](ADR-0090-ime-pull-text-store-contract.md) and
  [ADR-0142](ADR-0142-text-store-commit-gate-and-owner-code-containment.md) (the text store, its
  sessions, the one write-back and the generation that drops a stale one),
  [ADR-0214](ADR-0214-selection-area-text-runs.md),
  [ADR-0282](ADR-0282-links-in-selectable-text-hold-their-own-runs.md) and
  [ADR-0487](ADR-0487-a-text-run-keeps-its-identity-through-an-edit.md) (the runs selectable text
  publishes, the regions that host them, and a run's identity through an edit),
  [ADR-0223](ADR-0223-authored-semantics-regions.md) (the regions a render object authors around
  its children),
  [ADR-0478](ADR-0478-a-render-object-whose-paint-panics-is-left-out-of-its-frame-poisoned-until-marked-again-and-reported-as-a-contained-panic.md)
  (§4: a node whose paint is poisoned keeps its own semantics and presents no child) and
  [ADR-0483](ADR-0483-an-unchanged-subtree-keeps-its-semantics-nodes-and-a-move-is-its-containers-transform.md)
  (an unchanged child keeps its nodes),
  [ADR-0226](ADR-0226-semantics-reading-order-and-sibling-barriers.md) (reading order by key),
  [ADR-0224](ADR-0224-geometry-aware-semantics-child-selection.md) (a parent says which children
  the semantics walk visits),
  [ADR-0412](ADR-0412-a-derived-view-that-is-partialeq-skips-the-rebuild-of-an-equal-view.md) (a compared view
  compares everything its build reads),
  [ADR-0313](ADR-0313-a-generational-slot-never-mints-an-id-twice.md) (an id is minted once),
  [ADR-0097](ADR-0097-no-process-global-state-gate.md) (a private id counter is a `static` a
  crate may hold),
  [ADR-0323](ADR-0323-a-value-stays-on-the-owner-thread-unless-its-signature-names-what-crosses.md)
  (§1: state its owner thread alone touches is behind an `Rc`),
  [ADR-0287](ADR-0287-owner-state-is-committed-before-user-code-runs.md) and
  [ADR-0281](ADR-0281-a-destructor-that-panics-during-an-unwind-aborts-as-in-std.md) (an owner
  commits its state before it runs code it does not own, a destructor included),
  [ADR-0409](ADR-0409-every-catalog-widget-has-a-gallery-page-held-by-the-gallerys-own-test.md) (every catalog export is shown
  or classified)
- **Revised:** 2026-12-28: a child of the editable keeps its place in the text as its offset, and
  its readers take the scroll off (§5, step 4); the field hands its text with the placeholders'
  offsets and builds no spans, and what a chip's child keeps through an undo is stated by frame
  (§11). 2026-12-30: an end that a key takes to an end of the line is one in the text with no
  host (§6)
- **Sources:** `flutter/flutter@fd84ba6d` (3.50.4; `paragraph.dart`, `editable.dart`, `text.dart`,
  `text_painter.dart`, `widget_span.dart` and `editable_text.dart` are under
  `packages/flutter/lib/src/` in `rendering/`, `painting/` and `widgets/`),
  `androidx/androidx@a6cc50a3`, `DioxusLabs/blitz@984c8fff`, `linebender/xilem@1b91b693`,
  Parley 0.14.0 and `parley_engine` 0.14.0 as published on crates.io, the version
  `Cargo.toml:584` pins, `icu_segmenter` 2.4.0 as `Cargo.lock` resolves it, and the bindings
  the workspace pins for the two platform constants of §10 (`windows` 0.62.2, `objc2-app-kit`
  0.3.2); each cited inline with its path and lines. Code on `main` is cited as `path:line` at
  `d6253c3ed`

## Context and problem statement

Text on `main` holds no box. An icon in a sentence, a mention in a message and a chip in a
recipient field each need a widget that sits on a line of text, breaks with it and counts as one
position in it. The span types name a placeholder, and nothing lays one out:

| Fact on `main` | Evidence |
|---|---|
| A span's children are text spans, so a placeholder can only be the root of a tree | `InlineSpan` is `Text` or `Placeholder` (`crates/flui-painting/src/typography/text_spans.rs:20`), and `TextSpan.children` is `Vec<TextSpan>` (`:278`) |
| A placeholder states its own width and height, and no type carries a measured box to the shaper | `PlaceholderSpan` (`text_spans.rs:488`); `PlaceholderDimensions` (`:570`) has no reader outside its file and one line in `crates/flui-painting/src/typography/README.md:14` |
| A placeholder is shaped as the glyph of U+FFFC, with no style | `for_each_authored` (`crates/flui-painting/src/text_painter/measure.rs:407`, the placeholder at `:433`), whose documentation says the caller tracks positions separately (`:361`) |
| The shaper is given no box, and every reader of a placed line passes over one | `ParagraphSpec` has spans, sizes and a box and no inline boxes (`crates/flui-painting/src/parley_text/shape.rs:58`); `PositionedLayoutItem::InlineBox` is skipped by the kept line's glyph runs (`parley_text/shape/kept_line.rs:105`), by the test for one line height (`parley_text/line_ends.rs:631`) and by the check of placed geometry (`shape.rs:1257`) |
| A shaped text is kept under a key that names every field of its spec, in three parts: what it is shaped from, the rules that end and place its lines, and its box | `TextKey::of` destructures `ParagraphSpec` with no rest pattern (`parley_text/shape_cache.rs:445` to `:461`); `LineRules` (`:426`), `BoxSides` (`:438`) |
| A shaping is moved to another box without being shaped again: its lines are added up from a table of line ends, or Parley breaks them where the text has no table | ADR-0491; `Start::Lines` and `Start::Shaping` (`shape.rs:1036`, `:1039`), `CacheLookup::InAnotherBox` and `CacheLookup::ByOtherRules` (`shape_cache.rs:398`, `:401`); `text_context_rebreaks` counts Parley's breakings (`crates/flui-painting/src/testing.rs:103`) |
| A text of one glyph run on one line is kept as a label, without Parley's layout | ADR-0533; `Label::of` takes one span and one glyph run (`parley_text/shape/label.rs:85`, `:93`, `:102`) |
| An ellipsis hides one range of a line, at its start, its middle or its end, and the shaping holds the whole text | ADR-0503 §3 and §6; `holds_whole` compares the spans alone (`shape.rs:403`) |
| One shaping of a text is one Parley build, or two where a weight is synthesized, and the counter counts it once | `shape_spans` (`shape.rs:1582`, the count at `:1590`) calls `shape_spans_spaced` (`:1626`) at `:1612` and, with the advances of a synthetic bold, again at `:1620`; `text_context_shapings` (`testing.rs:94`) |
| Both text objects are leaves | `RenderParagraph` (`crates/flui-objects/src/text/paragraph.rs:949`, `:950`, and its module documentation at `:19`), `RenderEditable` (`crates/flui-objects/src/text/editable.rs:951`, `:952`) |
| A field of many lines is laid out in blocks by a painter of one text in one style, which names placeholders among what it does not serve | `FieldText` is `Line(TextPainter)` or `Lines(LongTextPainter)` (`crates/flui-objects/src/text/editable/field_text.rs:21`); `LongTextPainter` (`crates/flui-painting/src/text_painter/long_text.rs:54`, its documentation at `:51`) |
| A paragraph's spoken label reads a placeholder as U+FFFC | `SemanticsPieces::of` (`text_spans.rs:163`) |
| `Text` is one element that owns its paragraph, compared with the view it replaces; `RichText` holds a span and no child, and `Text::rich` takes a `TextSpan` | `impl StatefulRenderView for Text` (`crates/flui-widgets/src/text/text.rs:397`), its equality (`:275`), `Text::rich` (`:137`); `RichText` (`crates/flui-widgets/src/text/rich_text.rs:44`, `:65`) |
| A render view with state builds one child | `RenderViewState::child` (`crates/flui-view/src/view/stateful_render.rs:131`), read once by the element (`crates/flui-view/src/element/stateful_render.rs:173`) |
| A field's text is one shared string: a clone counts a holder, and an edit copies the text only when another holder keeps the older version | `EditingSnapshot` (`crates/flui-widgets/src/text/editing_text.rs`), ADR-0492 §6; `ControllerInner::text` (`crates/flui-widgets/src/text/controller.rs`) |
| The field undoes and redoes its edits from steps that hold the removed and the inserted text | `EditHistory` and `Step` (`crates/flui-widgets/src/text/edit_history.rs:34`, `:23`), `Step::between` (`:132`), `TextEditingController::undo` and `redo` (`controller.rs:1033`, `:1039`); `set_text` begins a new history (`:692`) |
| An input session edits a copy of that text by range and writes the whole copy back | `Doc` (`crates/flui-widgets/src/text/text_store.rs:111`), `Doc::replace` (`:193`), the session's copy (`:599`), `write_back` (`:619`) and `SessionWrite` (`controller.rs:198`) |
| An application edit drops a session that opened before it | `ControllerInner.generation` (`controller.rs:157`), `write_session` (`:1139`) |
| The caret, the mask and every published position step by one grapheme rule | `flui_painting::text_boundaries` (`crates/flui-painting/src/text_boundaries.rs:1`), which `controller.rs:11`, `editable_text/obscuring.rs:10`, `parley_text/caret.rs` and the selection area read |
| Each host writes a platform edit to the store as range replacements. The web and Android hosts narrow a new value to the one range it changed, by the caret where the text does not say; the Linux host applies one `done` as several writes | `session.replace` in `crates/flui-native/src/text/apple/client.rs:759`, `:784` and `:873`, `text/android.rs:236`, `text/windows/acp.rs:377`; `diff` (`text/ime.rs:82`), called at `text/android.rs:556` and `text/web.rs:368`; `apply` (`text/linux/text_input.rs:529`) |
| The workspace narrows one text to another in one place below the widgets | `TextEdit::between` (`crates/flui-foundation/src/text/edit.rs:19`): the shared start, then the shared end of the rest, on whole characters |
| The store tells the platform of an application edit by comparing texts, and `on_changed` compares committed texts | `report_app_changes` (`text_store.rs:506`, the comparison at `:511`, the change at `:521`); `write_back` (`:638`, `:664`); `EditObserver::around` (`crates/flui-widgets/src/text/editable_text/edit_observer.rs:30`) |
| A composition's origin is read to build the committed text and is never written into the text | `Doc::committed` (`text_store.rs:150`), `CompositionLedger` (`crates/flui-interaction/src/text_input/composition_ledger.rs:1`) |
| Text leaves a field through `selected_text` | copy and cut (`editable_text/clipboard.rs:105`, the read at `:113`), the primary selection (`claim_primary`, `:256`, the read at `:273`) |
| A selection area copies slices of each text's plain text | `joined` (`crates/flui-widgets/src/text/selection_area/mod.rs:898`), the text each entry shares with its paragraph (`:1211`) |
| A field publishes its text as its semantics value, and assistive technology sets that value whole | `crates/flui-widgets/src/text/editable_text/field_view.rs:234` and `:246`, `set_text` (`editable_text/field_semantics.rs:72`), which calls the controller's `set_text` (`:74`) |
| The editable scrolls its text inside its own layout and clips it to its box | `text_width_constraints` (`editable.rs:778`), `scroll_x` written in `perform_layout` alone (`:997` to `:1001`), the clip in `paint` (`:1134`) |
| A render object's regions are read before all of its children or after all of them, whether or not the children are presented | `SemanticsRegions` (`crates/flui-semantics/src/regions.rs:56`); the walk appends the first list (`crates/flui-rendering/src/pipeline/owner/semantics.rs:958`), each child's fragments in slot order under `presents_children` (`:971`, the test at `:773`), then the second list (`:1084`) |
| A non-link paragraph publishes one label, and one that routes links reads by regions keyed in three spaces | `describe_semantics_configuration` (`paragraph.rs:1226`), `semantics_regions` (`:1183`); `RegionIdentity` (`crates/flui-objects/src/text/paragraph/links.rs:505`) |
| Three records hold what a layout showed, and a test finds every type that keeps one | `OverflowClip`, `SliverParts` and `InlineParts` (`crates/flui-objects/src/shown.rs:1`); `RECORD_TYPES` and `every_keeper_of_a_shown_record_runs_the_shared_row` (`crates/flui-objects/tests/harness/shown.rs:3791`, `:3972`) |
| The workspace is on Parley 0.14.0 | `Cargo.toml:584` |

Flutter gives a span a widget (`WidgetSpan`) and lays its render object out inside the
paragraph. Its record, read at 3.50.4:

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
| Parley 0.14.0 | An inline box is an atomic inline: one U+FFFC in the text, a grapheme and a shaped run of its own with no glyph. It is aligned against the style of the span its character sits in. Its `id` is copied to the placed box. Its size and alignment are edited in a built layout: the edit sets the box's advance at once and reaches the lines when they are broken again. A box whose index is not a U+FFFC, or two boxes on one, panic when the layout is built, and a U+FFFC with no box is ordinary text, clustered by UAX #29 | `InlineBox` (`parley-0.14.0/src/inline_box.rs:15`, the rules at `:21` to `:25`), its parent style (`src/builder.rs:620`), `PositionedInlineBox` (`src/layout/line.rs:237`, built at `:339`), a box found as a cluster with no glyph inside its run (`line.rs:386`), `Layout::edit_inline_box` (`src/layout/layout.rs:179`) and `place_inline_object` (`src/layout/data.rs:323`), the panics (`src/builder.rs:96`), `AlignmentBaseline` (`src/style/mod.rs:138`); `AnalysisOptions::inline_objects` (`parley_engine-0.14.0/src/analyzer.rs:107` to `:135`) |
| Blitz | Builds its inline layout once with empty boxes, sets each box's measured size with `edit_inline_box`, breaks the lines and reads each placed box by its `id` | `packages/blitz-dom/src/layout/inline/build.rs:215`, `layout.rs:563` and `:1141` |
| Compose | A string id is appended to the text with an alternate text, and a map from id to content is passed beside it. An id the map does not hold shows the alternate text. The placeholder's size is authored in `sp` or `em`, and the child is measured to it. The placed rectangles are a list with `null` for an ellipsized placeholder | `appendInlineContent` (`compose/foundation/foundation/src/commonMain/kotlin/androidx/compose/foundation/text/InlineTextContent.kt:48`), `Placeholder` (`compose/ui/ui-text/src/commonMain/kotlin/androidx/compose/ui/text/Placeholder.kt:38`), `BasicText.kt:749` |
| Masonry and Xilem | No inline elements in text: the workspace does not name Parley's `InlineBox` | a search of `linebender/xilem@1b91b693` |
| Editors on the web | A document is a tree, and an atomic inline node counts as one position; the platform's own editing surface holds a replaced element or a non-editable island in editable content | the [ProseMirror guide](https://prosemirror.net/docs/guide/), "Indexing"; [CSS Display 3](https://www.w3.org/TR/css-display-3/), "atomic inline" |

Which shape ties a child to its place in a paragraph, who measures it and when, and what does a
field's value hold so that no edit, from the controller, from its history or from an input
method, can separate a chip from its position?

## Decision drivers

- One offset space. The text model, the shaper, the platform's input method and assistive
  technology count the same positions. Parley 0.14.0 requires one U+FFFC per box
  (`src/inline_box.rs:21`), and a U+FFFC is one scalar, one UTF-16 unit and three
  UTF-8 bytes.
- Two lists that a reader zips are where Flutter's defects come from: the boxes against the
  children, the nodes against the placeholders, the span's text against the value's.
- A span tree is rebuilt on every build, so an identity stored in it either changes each build
  or needs a second owner that remembers it.
- In a field an ordinal is not an identity: after a deletion the n-th placeholder is another
  chip.
- What an input method wrote is what the store holds. A store that alters the text it was
  handed leaves the platform's copy of the document out of step with its own. On the web that
  copy is an element's own value, which the host mirrors (`text/web.rs:363`), so a store that
  removes a character has to rewrite the value under the input method that is editing it.
- A write keeps what it hands back. An input method, an application and assistive technology
  each write text they read: a reconversion confirmed or cancelled writes its range again, and
  a whole value is set to the old one less a word. A chip whose character is in the text an
  edit brings is there after that edit. The unit is one edit of the document, which for an
  input session is everything it writes at one place under one lock of the store: a Wayland
  input method's `done` deletes and commits in separate writes
  (`text/linux/text_input.rs:529`), and a text service may call TSF's `SetText` more than
  once under the lock it was granted. A chip whose character an edit drops is gone with that
  edit, and a later edit that brings a U+FFFC brings a character.
- Every writer of text gets the same answer. A rule two hosts hold, as the narrowing of a new
  value is held by the web and Android hosts on `main` (`text/ime.rs:82`), leaves the others,
  an application's `set_text` and a screen reader's set of the value with another. A rule one
  host holds for the edits it splits leaves the next host that splits one without it.
- Text does not say which of two equal characters a writer kept. An identity guessed wrong
  leaves one chip standing under another's id, which an application reads as the wrong
  recipient; a chip that became a character is visible and harms nothing.
- A chip's data has one owner. Data an application keeps beside the value, keyed by an id, is
  a second list: it has to outlive a chip for as long as an undo can bring the chip back, and
  nothing that reads the value says when that ends.
- A listener of the controller runs inside the edit that notifies it
  (`crates/flui-widgets/src/text/controller.rs:1171`), before the caller of that edit has what
  the edit returns.
- `flui-painting` is below `flui-view` and cannot hold a view.
- Text sizing is not one factor (ADR-0183), so there is no scale to give a child.
- The frame path is synchronous, and the only code a paragraph's layout runs that it does not
  own is its children's layout.
- A child that changes its size must not cost a shaping of the text around it, in a paragraph
  an ellipsis cuts and in a field of many lines too.

## Considered options

1. Span children are inline spans; a measured placeholder is the paragraph's child at its
   ordinal and a Parley inline box whose size is edited in place; a field's value is one type
   holding the text and a list of placeholder positions, each with its id and the content the
   application gave it, which is its data and builds the child the field shows for it. The
   value is changed by a range replace and an insert. A replace is narrowed to the stretch of
   its range that the text changes, and a stretch that brings as many U+FFFC as it held leaves
   each of them what it was.
2. Flutter's form: the widget inside the span, the children extracted by a walk, the
   dimensions and the boxes as lists zipped at each reader, a nullable offset per child, and a
   field whose value is a string beside spans the application builds.
3. An id in the span and a map of children beside the text, Compose's form.
4. A span tree of the widget layer that holds views and is lowered to the painting tree.
5. Sizes authored in the span only, the child fitted to them.
6. In a field, ordinals alone, with U+FFFC removed from the text each edit inserts.
7. In a field, one id for each U+FFFC of the text in order, with U+FFFC removed from the text
   each edit inserts. This is the rule of the feature's approved spec.
8. The value holds the text a placeholder stands for, and a map between the value's offsets
   and the paragraph's.
9. The value is a document tree with atomic nodes.
10. The widget layer flows text runs and widgets itself.
11. The value of option 1 with a replace that removes every placeholder of its range, a U+FFFC
    of its text being always a character.
12. The value of option 1 with a replace that keeps a placeholder where its text holds U+FFFC
    at the same offset.
13. The value of option 1 with the count of U+FFFC read over the whole range of a write, the
    narrowing left to the hosts that have a caret.
14. The value of option 1 with a narrowing that always takes the shared start first, also
    inside a run of placeholders.
15. A field that holds a placeholder is laid out as one paragraph, and the blocks of ADR-0492
    serve only a field without one.
16. The box sizes are part of what a text is shaped from, so that another size is another
    shaping.
17. The value of option 1 with each write of an input session read alone, a host folding into
    one write the edits it splits.
18. The value of option 1 with ids alone: the application keeps each chip's data in a table of
    its own keyed by `PlaceholderId`, and gives the field a builder from an id to its child.
19. The value of option 1 with the content as a type parameter, `EditingText<C>`, carried by
    the controller, the history, the store and the field.
20. The value of option 1 with the content as `Rc<dyn Any>` beside the id, and the child still
    built by a builder the field is given.
21. A text nested in a paragraph is left out of the selection area around it, or kept as a
    text of its own after its paragraph, as `main` orders it.
22. The placeholder of option 1 with `build` handed the id alone, the child finding a
    controller by itself.

## Decision

Chosen option: 1, because both lists a reader needs have one entry per placeholder by
construction, because the shaper Parley 0.14.0 ships already treats a box as one position that
moves with its line, because a value that keys its placeholders by position never has to
change text it was handed and keeps a chip through every write that hands its character back,
whoever writes and however much of the value the write covers, and because a placeholder that
carries its content leaves an application no table to keep beside the value: what a chip
stands for is in the value for as long as the value or its history can show the chip.

It builds on the records the text pipeline follows on `main`. A box's size is edited in a
shaping that is moved to another box, not shaped again (ADR-0491). The shaping of a cut
paragraph holds its whole text, so a box is a unit of the cut like a cluster (ADR-0503). A
text with a box keeps Parley's layout and is never a label (ADR-0533). A field of many lines
takes its boxes block by block (ADR-0492), and its value is shared and copied on a write as
its text is (ADR-0492 §6). The children are laid out by one sequence, which is one body under
ADR-0521. The field's history restores a chip with its id and its content. §9 takes the range
replace and the one type from the value option 7 describes and reverses its rule for a U+FFFC
a write brings; "What acceptance writes, and what each change rewrites" lists the spec text
that reversal rewrites.

### Targets

`text_context_shapings` counts the calls of `shape_spans` (`shape.rs:1582`, `testing.rs:94`):
one for each text that is shaped, whether Parley builds it once or, for a text whose weight is
synthesized, twice (`:1612`, `:1620`). `text_context_rebreaks` counts the times Parley finds
the lines of a text it has shaped (`testing.rs:103`).

| Target | Bar | Held by |
|---|---|---|
| A child that changes its size between two layouts of the same text | 0 shapings, whatever the paragraph is, and one breaking where its box does not place its lines: in a wrapped paragraph, in one an ellipsis cuts and in one whose weight is synthesized. Two where it does, in centred, right-aligned, justified and right-to-left text, as at any width that moves such lines: the first finds how wide the paragraph is, the second sets its lines in that width (Flutter builds the paragraph again; Blitz edits the box) | `a_changed_placeholder_size_breaks_lines_again_without_shaping`, over `text_context_shapings` and `text_context_rebreaks`: one row for each of these paragraphs asserts both counts |
| A child that changes its size in a field of many lines | 0 shapings, and one breaking of the block that holds it, with no other block laid out, where the box does not place its lines and the widest line stays. Where the box places them and their widest line changes, each block that holds a placeholder breaks once more, and the others move by the ends of their lines | `a_changed_placeholder_size_lays_out_its_block_alone`, over the same two counters: a row for lines at the start and one for centred ones |
| A paragraph with no placeholder | the layouts, snapshots and heap counts of `main`, a label and a table of line ends where it has them today | `text_without_placeholders_shapes_as_before`; the scenarios of `flui-widgets`' `tests/perf.rs`, which count `paragraphs_shaped`, with unchanged baselines |
| A layout of a paragraph with children | each child laid out once, and its baseline asked only under `PlaceholderAlignment::Baseline` | `harness_paragraph_lays_each_inline_child_out_once` |
| An intrinsic width of a paragraph with children | 0 shapings where the painter holds a shaping of the text, the committed layout's or one a question left: the boxes are edited in the copy the painter keeps for questions. One shaping where it holds none | `an_intrinsic_width_asked_with_other_boxes_shapes_nothing` (the minimum and the maximum after a layout, each with its own boxes) and `an_intrinsic_width_asked_first_shapes_once`, over `text_context_shapings` |
| A placeholder in the text | one position: one scalar, one UTF-16 unit, one grapheme, one caret stop, one deletion | `a_placeholder_takes_one_text_position`, `an_object_replacement_character_is_a_grapheme_and_a_word_of_its_own`, `harness_editable_backspace_removes_an_inline_child_whole` |
| A mark beside a chip | a comma, a full stop and a closing bracket stay on the chip's line and an opening bracket stays with the chip after it, as beside a word (Parley's builder allows a break on both sides of a box) | `a_box_keeps_the_punctuation_beside_it_on_its_line`, one row for each of the four marks, and `a_line_breaks_beside_an_object_replacement_character_as_uax_14_says` |
| An edit of a value that holds no placeholder | the allocations of the same edit of a shared string: none where no other holder keeps the older text, one copy of the text where one does | `an_edit_of_a_value_without_placeholders_copies_only_a_shared_one`, under `CountingAllocator` |
| An edit of a value that holds placeholders | none beyond the text's where no other holder keeps the older value; one more where one does, the copy of the list, which shares each content; `insert_placeholder` allocates once, for the content it is given | `an_edit_of_a_value_with_placeholders_allocates_only_for_its_text`, under `CountingAllocator` |
| A key typed in a long field | the counts of `main`: the narrowing of a write reads its range and its text, never the rest of the value | `perf_scaling_a_key_in_a_long_field_costs_what_it_does_in_a_short_one` (`crates/flui-widgets/tests/perf/long_field.rs:76`), with unchanged baselines |
| A write that hands a chip's character back | the chip kept with its id, and the store's text equal to the text written, whether the write is a range replace, a whole `set_text`, a set by assistive technology or a session's | `a_write_that_hands_a_chips_character_back_keeps_the_chip` (one table: the same text, another text around the character, a `set_text` of the value less one chip, the same set through the semantics action, and each through an input session) |
| What an application writes | `text.widget(Chip::new("Ada"))` inside the span it styles or links (`styled`, `nested`), and `controller.insert_placeholder(Recipient { name, address })` for a chip in a field, whose data and whose child are that one value: no table keyed by an id, and no list to keep in step | `a_widget_nested_in_a_styled_span_is_laid_out_in_the_text`, `a_field_builds_one_inline_child_per_placeholder_in_its_value`, `a_placeholders_content_is_read_back_from_the_value` |
| A chip's data | in the value from the notification of the edit that inserts the chip, and for as long as the value or a step of its history holds the chip: a listener reads it inside `insert_placeholder`, and an undo brings it back with the chip | `a_listener_reads_an_inserted_placeholders_content_inside_the_edit`, `undoing_a_deleted_chip_restores_its_id` (the content with it), `a_content_is_dropped_when_nothing_can_show_its_chip` |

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
    /// The span states it. `baseline_offset` is the distance from the box's top down to its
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

impl PlaceholderSpan {
    /// A box of the stated size whose baseline is its bottom edge.
    pub fn fixed(width: f64, height: f64, alignment: PlaceholderAlignment) -> Self;
    /// A box the paragraph's child at its ordinal sizes.
    pub fn measured(alignment: PlaceholderAlignment) -> Self;
}

/// What the owner of a measured placeholder's box measured, and nothing the span states.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlaceholderDimensions {
    pub width: f64,
    pub height: f64,
    /// From the box's top down to its baseline; `None` is the bottom edge.
    pub baseline_offset: Option<f64>,
}
```

`PlaceholderSize` is closed, with the reason `InlineSpan` gives for its own closure
(`text_spans.rs:16`). A placeholder holds no identity and no view, so `PlaceholderSpan` keeps
`PartialEq`. The types keep the `serde` derive the feature gives them (`text_spans.rs:15`,
`:271`, `:487`, `:569`), and two serialized forms change: that of `PlaceholderSpan`, with its
fields, and that of every `TextSpan` that has a child, since each child is then an `InlineSpan`,
which serializes under its variant's name where a `TextSpan` child is the bare struct today. No
snapshot or fixture in the repository stores either.

`InlineSpan::Placeholder` holds its span behind an `Arc`, as `InlineSpan::Text` does: the size form makes
`PlaceholderSpan` larger than the two words every other span takes in its parent's list, in a painter and
in `RenderParagraph`, whose size a compile-time assertion bounds (`crates/flui-objects/src/text/paragraph.rs:83`).

What the painting change replaces, each with every user in the workspace, in that change:

| On `main` | Becomes |
|---|---|
| `TextSpan.children: Vec<TextSpan>` (`text_spans.rs:278`), `with_children(Vec<TextSpan>)` (`:349`), `with_child(TextSpan)` (`:368`) | `Vec<InlineSpan>`; both constructors take `impl Into<InlineSpan>` items, so a call that passes text spans compiles as it does today |
| `PlaceholderSpan`'s `width`, `height` and `baseline_offset: f64` (`:488`) | `PlaceholderSize::Fixed`: a measured box takes all three from its child |
| `baseline_offset`, documented "Offset from baseline" with `0.0` as its default (`:498`), which nothing reads | the distance from the box's top down to its baseline, `None` for the bottom edge: the meaning Parley's `InlineBox::baseline` has (`inline_box.rs:33`) and the one a child's reported baseline has. The meaning changes, not only the place |
| `baseline: Option<TextBaseline>` (`:496`) | `TextBaseline`, alphabetic unless set: only the baseline alignments read it, and Flutter asserts that it is set for them (`widget_span.dart:82`) |
| `PlaceholderSpan::new(width, height, alignment)` (`:505`) | `PlaceholderSpan::fixed`, and `measured` for the other form |
| `PlaceholderSpan::with_baseline(baseline, offset)` (`:518`) | the `baseline` field and `Fixed`'s `baseline_offset` |
| `PlaceholderSpan::width`, `height`, `alignment`, `area` and `aspect_ratio` (`:527` to `:555`) | removed: the fields are public, and a measured placeholder has no width, height, area or ratio |
| `PlaceholderDimensions`' `alignment` and `baseline` and its five-argument `new`, `alignment`, `area` and `aspect_ratio` (`:570` to `:634`) | removed: the span is the one source of alignment and baseline, where Flutter copies both into each dimension |
| The walkers that read `children` as text spans: `links` (`:126`), `SemanticsPieces` (`:148`), `TextSpan::to_plain_text` (`:416`), `visit` (`:434`), `layout_affecting_eq` (`:112`, `:297`), `for_each_authored` (`measure.rs:407`), the paragraph's single-span test and cursor walk (`paragraph.rs:907`, `:935`) and its link walk (`paragraph/links.rs:214`, `:259`) | walkers of `InlineSpan` children, which the compiler names one by one: `Vec<TextSpan>` and `Vec<InlineSpan>` share no iteration item |
| `TextSpan::link_covers_text` (`:402`), read by `InlineSpan::links` (`:128`) and the paragraph's link walk (`paragraph/links.rs:235`) | `link_covers_content`: a link covers a placeholder as it covers text (§8) |
| The tests that build a placeholder (`crates/flui-painting/tests/values.rs:2265`, `tests/text_painter_unit.rs:964`) or match a span's variant (`crates/flui-widgets/tests/text.rs:567`) | the new constructors and the children's type |

None is deprecated: the old forms are deleted in the change that brings the new ones, so no
`docs/gaps.md` entry is owed for them.

A U+FFFC that a `TextSpan`'s own text holds is ordinary text, shaped with the font's glyph for
it. A placeholder is a `PlaceholderSpan` node and nothing else. `InlineSpan::to_plain_text`
(`text_spans.rs:55`) keeps one U+FFFC for each placeholder, fixed or measured, since it is the
text offsets are counted in.

### §2 A measured placeholder belongs to the child at its ordinal

```rust
/// The place of a measured placeholder among the measured placeholders of a span tree, in
/// document order: a span before its children, the children in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PlaceholderOrdinal(u32);

impl InlineSpan {
    /// How many measured placeholders the tree holds.
    pub fn measured_placeholders(&self) -> usize;
    /// The byte offset in `to_plain_text` of each placeholder's character, in text order, with
    /// the ordinal of each measured one; `None` for a fixed one.
    pub fn placeholder_offsets(&self) -> Vec<(usize, Option<PlaceholderOrdinal>)>;
}
```

The n-th measured placeholder of the tree belongs to the paragraph's n-th child. The ordinal is
derived by one walk of the tree in document order (`InlineSpan::placeholders`,
`text_spans.rs`) and is stored nowhere, so it has no lifetime: a span tree rebuilt each build
names the same children, and a child's state follows ordinary reconciliation, by its key or its
place among the children. A fixed placeholder has no ordinal and no child.

Three lists are indexed by ordinal: the children `InlineContent` holds (§8), the render
children, and the rectangles the painter answers (§4). Each has one entry per measured
placeholder, and the count check of §4 is what makes an ordinal a valid index of all three.

### §3 A placeholder is one position in the text and one inline box to the shaper

The flattening walk visits a placeholder as a shaped span of its own: the text U+FFFC with the
merged style of the span that holds it, or the paragraph's default style for a placeholder at
the root. On `main` it is visited with no style (`measure.rs:433`). The placeholder so has an
entry in `ResolvedText.spans` and a resolved size in its `answers` like any text span
(`measure.rs:347`, ADR-0183), `holds_whole`'s span-length test counts its three bytes
(`shape.rs:403`), and Parley resolves the box's alignment against that style, the style of
the run its character sits in (`builder.rs:620`). A chip in a 24-pixel span is aligned against
the 24-pixel font.

The boxes are read by a walk of the same tree in the same order (`InlineSpan::placeholders`), at every
layout, also one that has nothing to lay out: the byte offset of the character, the placeholder's size form
and alignment, and its ordinal if it is measured. `ParagraphSpec` gains the list:

```rust
// crates/flui-painting/src/parley_text/shape/spec.rs
pub struct ParagraphSpec<'a> {
    /// The boxes the text holds, in text order.
    pub inline_boxes: &'a [InlineBoxSpec],
    // the fields of today
}

/// One box of a paragraph's text.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InlineBoxSpec {
    /// The byte offset of its U+FFFC in the spans' joined text.
    pub offset: usize,
    pub width: f32,
    pub height: f32,
    /// From the box's top down to its baseline; `None` is the bottom edge.
    pub baseline_offset: Option<f32>,
    pub alignment: PlaceholderAlignment,
}
```

Each entry is passed to Parley as an `InlineBox` whose `index` is the recorded offset and whose
`id` is the entry's index in the list. The placed box is read back by that `id`
(`PositionedInlineBox::id`), never by counting the boxes seen. A placeholder is not shaped as a
glyph. Offsets, selection and published runs keep one position for it.

**The key.** `TextKey::of` does not compile until it names the new field
(`shape_cache.rs:445`), and the field is held in none of the key: the kept layout has the boxes. Where they stand
is part of what a text is shaped from: a box is a run and a grapheme of its own
(`analyzer.rs:126` to `:131`), so the offsets are in the hash a text is found by, and are compared with
those of the kept shaping, which holds them as it holds the text (`:414`). How large each box is,
where its baseline lies and how it is aligned end and place the lines and shape nothing, so
they are hashed with `LineRules` (`:426`) and `BoxSides` (`:438`), and compared with the boxes
of the kept layout. A text the
cache keeps that is asked for with other sizes is so `CacheLookup::ByOtherRules` (`:401`): only its
shaping is the paragraph's.

**A box is built in every pass.** The boxes are pushed where the builder is made, in
`shape_spans_spaced` (`shape.rs:1626`, the builder at `:1718`), and not in `shape_spans`: a
text whose weight is synthesized is built twice (`:1612`, `:1620`), and the layout that stays
is the second. The shaping splits below are pushed in the same place for the same reason.

| `PlaceholderAlignment` | The box against the span that holds it | Parley's form |
|---|---|---|
| `Baseline` | the child's baseline on the span's baseline; a child that reports none sits with its bottom edge on it | `VerticalAlign::BASELINE`, with the box's `baseline` |
| `AboveBaseline` | bottom edge on the baseline | `BASELINE`, the box's `baseline` its height |
| `BelowBaseline` | top edge on the baseline | `BASELINE`, the box's `baseline` zero |
| `Top` | top edge at the top of the span's ascent | `TEXT_TOP` |
| `Bottom` | bottom edge at the bottom of the span's descent | `TEXT_BOTTOM` |
| `Middle` | the box's middle half an x-height above the span's baseline | `MIDDLE` |

The six names are Flutter's (`engine/src/flutter/lib/ui/text.dart:2843`), and the first five
place a box as that file documents them. `Middle` is the CSS rule Parley implements
(`AlignmentBaseline::Middle`, `src/style/mod.rs:148`), not Flutter's, which that file
documents as the middle of the placeholder on "the middle of the text": the middle of the
ascent and descent needs the span's font metrics, and Parley gives a caller only the root
span's before the lines are broken (`Layout::root_span_metrics`, `src/layout/layout.rs:79`).
The CSS rule costs no second pass and centres a box on lowercase text. `PlaceholderAlignment`
is `#[non_exhaustive]` (`text_spans.rs:646`), so a variant for the middle of the ascent and
descent, or one relative to the line, can join it.

**Line breaks beside a box.** Parley's builder gives every box a line break opportunity
before it and after it, whatever stands there (`break_before: Some(true)`, `break_after:
Some(true)`, `builder.rs:614`, `:615`, under a note that CSS's rule for an atomic inline is
not followed yet, `:612`). A comma, a full stop or a closing bracket after a chip may so begin
the next line, and an opening bracket before one may end a line, where a word in the chip's
place keeps each of them. The paragraph answers the pairs beside a box itself:

- **The class.** A box breaks as UAX #14 breaks U+FFFC, whose class is CB, a contingent
  break: LB20 gives it an opportunity on each side, and the rules above LB20 take one away.
  There is none after a box before a closing bracket, a question or exclamation mark or a
  slash (LB13), before a comma, a full stop, a colon or a semicolon (the infix separators),
  before a space (LB7) or a combining mark (LB9), and none before a box after an opening
  bracket, also across one space (LB14); none on either side beside a quotation mark (LB19),
  a no-break space (LB12, LB12a) or a word joiner (LB11). A letter, a digit, a hyphen, an
  ideograph and another box leave the opportunity. `parley_engine` holds the same rule for a
  side its caller leaves unset (`analyzer.rs:123`, `:147`); Parley's builder sets both sides
  and offers no way to unset one.
- **The source.** The answer is ICU4X's, from the module that is the one source of boundaries
  (ADR-0416 §6): `text_boundaries` gains
  `line_break_between(before_before: Option<char>, before: char, after: char) -> bool`,
  which asks the line segmenter about those code points. FLUI keeps no table of classes to
  move with Unicode's.
- **The seam.** `RangedBuilder::set_line_break_override` (`builder.rs:121`) takes a function
  that is asked about each pair of adjacent code points with the one before them
  (`LineBreakOverrideFn`, `parley_engine-0.14.0/src/break_overrides.rs:40`,
  `LineBreakContext`, `:11`), and its answer goes before the box's own two flags
  (`parley_engine-0.14.0/src/analysis.rs:991` to `:1006`). The paragraph's function answers
  `Some` of `line_break_between` for a pair that holds a U+FFFC and `None` for any other
  pair, so the text around a box breaks as Parley breaks it. A U+FFFC with no box has the
  same class and the same answers, from the function or from Parley's own analysis.
- **Only where a box is.** The function is set where the boxes are pushed, in every pass,
  and only for a text that holds a box: a text without one is built with no override, as on
  `main`, and pays no call for each pair. The rule is a function of the text and of where its
  boxes stand, which the key's first part holds, so the key gains nothing for it.
- **What it does not hold.** The function sees one code point before the pair, so an opening
  bracket, two spaces and a box may break before the box, which LB14 forbids. A chip and the
  mark after it that do not fit on one line together are still split by the break `main`
  allows inside a word that overflows its line (`shape.rs:1764`).

The rectangles are the ones Parley answers after bidirectional reordering, alignment and
justification: a box is a cluster of its run, placed at the run's running offset
(`line.rs:386`, `:339`). The check of placed geometry reads a box's position and size as it
reads a glyph run's, where it passes a box over today (`validate_glyphs`, `shape.rs:1243`, the
box at `:1257`), and a box that is not finite is `TextLayoutError::NonFiniteGeometry`.

**Boundaries.** Parley makes a box a grapheme of its own (`analyzer.rs:126`) and clusters a
U+FFFC with no box by UAX #29, which joins a following combining mark or joiner to it and a
preceding prepended mark before it. The boundaries module answers every U+FFFC as a grapheme of
its own (§9), so the shaper is made to agree for the ones with no box: it pushes a shaping
split before and after each U+FFFC that has no box. Parley documents the split as a grapheme
boundary "currently" (`RangedBuilder::push_shaping_split`, `builder.rs:81`, `:87`), so the
agreement is held by a test and not by Parley's contract:
`the_editor_steps_the_graphemes_the_painter_snaps_to` gains the rows of "Confirmation". A text
with no U+FFFC gets no split and shapes as on `main`.

**What a text with a box does not get.** Each follows from a record `main` builds on, and each
is a cost of a paragraph that holds a box, none of one that holds none:

- No label (ADR-0533). `Label::of` takes a line of one glyph run (`label.rs:102`), and a box
  is no glyph run, so a text with a box keeps Parley's layout.
- No table of line ends (ADR-0491 §1). A box makes its line as tall as itself, so the lines
  are not all as tall, which is one of the texts that record leaves to Parley. The test for
  one line height passes a box over today (`has_one_line_box`, `line_ends.rs:625`, the box at
  `:631`); it answers no for a layout that holds one. Parley so breaks the lines of such a
  paragraph at each width that moves them, as it does for a paragraph of two font sizes.

**A box under an ellipsis.** The shaping of a cut paragraph holds the whole text, and the
ellipsis hides one range of a line, at its start, its middle or its end (ADR-0503 §3, §6). A
box is one unit of that cut: its advance is its width, a cut may stand before it and after it
and never inside it, and it is kept or hidden whole (`units_of`,
`crates/flui-painting/src/parley_text/cut.rs:52`). A hidden box gives its line no height, as
ADR-0503 §3 gives a line the height of what it shows. The pieces a shown line has (`ShownLine::pieces`,
`shape/shown.rs:120`) hold its boxes among its clusters, each with the shift the cut
gives what stands after the hidden range, so every reader of a line meets a box in one place.
A start or a middle ellipsis hides a placeholder that stands before a kept one, so the
rectangles of §4 have a `None` before a rectangle, and no reader may stop at the first `None`.
A box cut by `max_lines` with no ellipsis is below the kept lines and has no rectangle.

**A box that changes its size.** A layout dropped because a placeholder's dimensions changed
is one whose shaping is the next layout's (`ReusableShaping::Shaping`, `shape.rs:1015`).
`holds_whole` (`shape.rs:403`) hands it on when its spans are the new spec's and its boxes
stand at the new spec's offsets. Where every box has the size, baseline and alignment it
had, the layout is moved to its box as on `main` (`Start::Lines`, `:1036`). Where one differs,
the layout takes the shaping alone (`Start::Shaping`, `:1039`, `:1398`): a shaping the cache
shares is copied first, as that arm copies one today (`:1405`), each box that differs is set
with `edit_inline_box`, and Parley breaks the lines. The hidden range of a cut paragraph is
found again from the edited units (`:1541`). The text is shaped again when the spans changed
and when a placeholder became a character or a character a placeholder; an ellipsis is no
reason, since a cut layout holds its whole text.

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
    /// the layout hides or cuts, and for an ordinal the text does not hold.
    pub fn placeholder_rect(&self, ordinal: PlaceholderOrdinal) -> Option<Rect>;
    /// One entry per measured placeholder of the committed layout, in ordinal order.
    pub fn placeholder_rects(&self) -> &[Option<Rect>];
}

// crates/flui-painting/src/text_painter/long_text.rs
impl LongTextPainter {
    /// Sets the text, and the byte offset of each U+FFFC of it that is a measured
    /// placeholder, in text order.
    pub fn set_text(&mut self, text: &str, placeholders: &[usize]) -> Invalidation;
    pub fn placeholder_rect(&self, ordinal: PlaceholderOrdinal) -> Option<Rect>;
}

// crates/flui-painting/src/text_layout/error.rs
pub enum TextLayoutError {
    /// The measurement was given another number of boxes than the text has measured
    /// placeholders.
    PlaceholderCount { measured: usize, supplied: usize },
    /// A box whose width or height is negative, not finite or outside `f32`.
    InvalidPlaceholderSize { width: f64, height: f64 },
    /// A box whose baseline is above its top, not finite or outside `f32`.
    InvalidPlaceholderBaseline { offset: f64 },
    /// A box named where the text has no U+FFFC, or out of the order of the text.
    InvalidPlaceholderOffset { offset: usize },
    // the variants of today
}
```

The boxes are an input of one measurement, beside the context and the sizing a
`TextMeasurement` combines (`measurement.rs:20`), so a dry probe and an intrinsic probe pass
their own and the painter keeps no setter. `layout`, `dry_size`, `dry_baseline`, the intrinsic
widths and `intrinsic_height` read them.

**The committed boxes are the layout's own.** Parley's layout holds the boxes it was built and
edited with (`Layout::inline_boxes`, `src/layout/layout.rs:168`), and the painter keeps no
second list. `layout` returns early today when the fonts, the sizing and the box are the
committed ones or the layout moves to the new box (`measurement.rs:55` to `:58`); the
measurement's boxes join that test, each compared with the layout's as the `f32` it holds.
Where they differ the early return is not taken, and `commit_layout` hands the committed
layout on as `ReusableShaping::Shaping` (`measure.rs:46`, `:65`), which is the branch §3's edit starts
from. A setter that changes the spans still drops the layout.

**The rectangles are read from the layout.** They are built the first time one is asked,
from the pieces of each shown line (`ShownLine::pieces`, §3), and dropped where the layout's lines move:
`TextLayoutCache::move_to_box` drops the painted paragraph there for the same reason
(`text_painter.rs:158`).

**An intrinsic width is asked with other boxes.** The committed layout answers the content
widths of its own shaping today (`widths`, `measurement.rs:164`; `content_widths`,
`shape.rs:434`), and for a text with a measured placeholder those were read with the committed
boxes. An intrinsic width is asked with the children's intrinsic widths as the boxes' widths
(§5), so the committed layout answers only where the measurement's boxes are its own.
Otherwise the painter answers from the copy it keeps for questions (`Probe`,
`text_painter/probe.rs:21`): the copy takes the committed shaping, or the one an earlier
question left, its boxes are edited, which sets each advance at once (`data.rs:323`), and the
content widths are read again. Nothing is shaped. The minimum and the maximum are asked with
different boxes and are two edits of the one copy. A painter that holds no shaping of the text
shapes it once, as for any first question.

**A long text takes its boxes by block.** `LongTextPainter` lays out blocks of a few whole
paragraphs, each a layout of its own (ADR-0492 §1), and takes the same `TextMeasurement`
(`long_text.rs:271`). A box belongs to the block that holds its byte: the block's spec carries
the boxes inside its text, at offsets from the block's start, and the slice of dimensions is
cut by the same counts. A block is touched by an edit of its text, as today (ADR-0492 §2,
`Blocks::edit`, `long_text/blocks.rs:231`), and by a box of its own whose size differs from
the one its layout holds; a touched block is laid out again, by §3's edit where its text is
the same, and no other block is. `placeholder_rect` bisects the blocks for the one that holds the
ordinal's offset, and answers in the painter's own space. The painter stays one text in one
style: a placeholder is one U+FFFC of that text at an offset the caller names, aligned by its baseline.

The count is checked once, here, for both text objects and both painters. A measurement whose
slice has another length than the text's measured placeholders is
`TextLayoutError::PlaceholderCount`, which reaches the pipeline as `RenderError::TextLayout`
(`crates/flui-rendering/src/error.rs:110`). The painter never asserts and never lays the text
out with the placeholders left out. `validate_request` (`shape.rs:1146`) also checks that the
boxes are in text order, that each one's offset is a U+FFFC of the joined text and that no two
share one, so Parley's two panics cannot be reached (`builder.rs:596`, `:603`): a caller of `ParagraphSpec` or
of `LongTextPainter::set_text` that names such an offset gets `InvalidPlaceholderOffset`.

`placeholder_rects` has one entry per measured placeholder, present or `None`. A child is
found at its own ordinal whatever was hidden, cut or fixed before it.

### §5 The paragraph measures its children, places them and shows the ones it placed

`RenderParagraph` and `RenderEditable` take children, with the box offset as parent data. One
layout:

1. Each child is laid out once under loose constraints. Its maximum width is the width the
   lines break at; where the text does not wrap, as in a field of one line
   (`editable.rs:778`), it is the object's own maximum width, and unbounded only when that is.
   Its height is unbounded.
2. Its baseline is read only when its placeholder aligns by `Baseline`.
3. The text is laid out with those dimensions (§4).
4. Each child whose ordinal has a rectangle is placed at it. A child of the editable is so placed
   in the text and not in the box, and what reads the place takes the field's scroll off it: paint,
   the hit test and `apply_paint_transform`. A field is scrolled between two layouts by a position
   shared with it (ADR-0485 §2): by a scrollable where it has many lines, and in both kinds by the
   focus on a chip (§11). That paints the field again and lays nothing out, so an offset less the
   scroll of the last layout would leave the child behind its line.

A child whose placeholder has no rectangle is laid out and absent: not painted, not hit, not
published. There is no nullable offset in parent data and no loop that stops at the first child
without one. What holds that answer depends on the form the text family has when the paragraph
change is written, and ADR-0521 §8 moves that family:

- **In ADR-0521's form** the object is a `BoxLayout` over `Many` children and the four steps
  are its one body. A child is a token: `Kid::layout` gives a `Laid` with its size and its
  line, the text is laid out between two children through `cx.text()`, which holds no loan
  across them (ADR-0521 §5), and a `Laid` that has a rectangle is placed. One that has none is
  dropped, and a dropped `Laid` is a hidden child for paint, hit testing, semantics and
  coordinates (ADR-0521 §3). Nothing else records what was shown. A question about the size
  runs the same body, in which `Kid::layout` asks the child and commits nothing.
- **In the form of `main`** (`RenderBox`, `paragraph.rs:949`, `editable.rs:951`) the objects
  take `Arity = Variable`, and what the pass decided is a record of its own in the `shown` module
  (`crates/flui-objects/src/shown.rs:1`), since neither of the other two fits: `OverflowClip`
  is one flag for a whole box (`shown.rs:127`), and `SliverParts` begins from sliver constraints
  (`:451`, `:476`).

```rust
// crates/flui-objects/src/shown.rs
/// The inline children a text object's layout placed on its lines: one answer per child, in
/// slot order.
pub(crate) struct InlineParts { /* private */ }

impl InlineParts {
    /// Shows no child until the pass commits.
    pub(crate) fn begin(&mut self);
    /// Keeps the children `rects` places, one entry per child. A pass that handed the object
    /// a stand-in size for a child commits nothing.
    pub(crate) fn commit(
        &mut self,
        ctx: &BoxLayoutContext<'_, Variable, BoxParentData>,
        rects: &[Option<Rect>],
    );
    /// Whether the last committed pass placed the child at `slot`.
    pub(crate) fn shows(&self, slot: usize) -> bool;
}
```

It keeps which children are shown and no rectangle: a child's place is its parent data, which
the same pass writes. It is under the module's contract: one writer, `perform_layout`, on every
exit; no answer from a stand-in size (`shown.rs:27`); readers that delegate. Paint, hit
testing and `visits_child_for_semantics` (ADR-0224) read `shows`. The transform to a child is its
parent data's offset, less the scroll in an editable, and `apply_paint_transform` answers no
absence: what a hidden child holds there is no place, so a reader of one asks first whether the
child is shown (`PipelineOwner::presents_to_semantics`, §6).
`InlineParts` joins `RECORD_TYPES` (`crates/flui-objects/tests/harness/shown.rs:3791`), so
`every_keeper_of_a_shown_record_runs_the_shared_row` (`:3972`) fails until `RenderParagraph`
and `RenderEditable` each run `hits_and_publishes_a_child_only_where_it_paints`. The change
that moves the text family to ADR-0521's form deletes the record with the methods that read
it; the steps, the constraints and the tests of "Confirmation" are the same in both forms.

What both forms decide alike:

- **Paint.** The selection behind the glyphs, the text, the shown children in ordinal order,
  then the highlight of each selected placeholder over its child, so a child that paints a
  background does not hide the selection. The editable paints its children inside the clip it
  paints its text in, and of its children only the ones whose box reaches into the field's: what a
  field draws grows with what it shows, not with the chips it holds.
- **Hit test.** The shown children from the last to the first, each inside its rectangle, then
  the object's own answer (`paragraph.rs:1131`). A child inside a link span, which
  `InlineContentBuilder::nested` builds (§8), is hit first, and
  the paragraph still routes the link, since the placeholder's position is in the link's run.
  A box hit test rejects a point outside the box, so a child of the editable that is scrolled
  out of the field is not hit.
- **Semantics clip.** The editable answers its own box as the approximate paint clip of each
  child, so the semantics and input-region walks cut a child where paint cuts it.
- **Intrinsic widths.** The minimum is asked with each child's minimum intrinsic width as its
  box's width, and the maximum with each child's maximum intrinsic width; a box's height does
  not enter a width and is zero. They are two questions with two sets of boxes (§4).
- **Intrinsic height and dry layout.** The height for a width, the dry size and the dry
  baseline measure each child dry under the constraints of step 1 for that width, and lay the
  text out with those sizes over every line. A child's dry baseline is asked only under
  `Baseline`, and a child that answers none sits on its bottom edge. A child whose dry layout
  is an error makes the object's dry layout that error: no size is guessed for it.
- **A child's size changes.** The child is not a relayout boundary of the object, which
  uses its size, so the object lays out again: the other children keep their layouts under
  unchanged constraints, and the text breaks its lines again without shaping (§3), in the one
  block that holds the child where the field has many lines (§4). Whether the relayout goes
  further up is the ordinary rule of the object's own constraints.
- **A field's text and its placeholders.** The editable is given its text and the byte offset
  of each placeholder in it, in one call (`RenderEditable::set_text`), and builds what its painter
  takes: a span tree of one style for a field of one line, and the text with its offsets for a field
  of many (§4). A field so has one path for each kind of line, with a placeholder or without.
  Offsets that are out of order, or of which one is at no U+FFFC, place none, and the count of the
  children refuses the layout.

### §6 Children are read where they stand

On `main` a parent cannot put a child's nodes between two of its regions. The walk reads the
regions before the children, each child's fragments in slot order, then the regions after
them (`crates/flui-rendering/src/pipeline/owner/semantics.rs:958`, `:971`, `:1084`). A reading
rank orders the children of one parent (ADR-0575 §1) and says nothing of its regions, so no order of
the children alone puts one between two regions. `SemanticsRegions` gains the
list that is missing:

```rust
// crates/flui-semantics/src/regions.rs
pub struct SemanticsRegions {
    pub before_children: Vec<SemanticsRegion>,
    /// Content read among the real children, in reading order.
    pub among_children: Vec<InterleavedRegion>,
    pub after_children: Vec<SemanticsRegion>,
}

/// A region read among a host's children.
#[derive(Debug, Clone)]
pub struct InterleavedRegion {
    /// The slot of the child the region is read before, or the number of children for a
    /// region read after the last one.
    pub before_child: usize,
    pub region: SemanticsRegion,
}
```

The walk reads `before_children`, then goes through the children by slot and appends, before
it considers the child at a slot, the entries of `among_children` whose `before_child` is at
or below that slot; after the last child it appends the rest, then `after_children`. An entry
is appended whether its child is visited or not, so a region before a hidden child is still
read. The list is read with one cursor: an entry whose slot is below its predecessor's is read
where the cursor stands, so no order of entries panics or drops one.

**The three lists are the host's own content, and all three are read whether or not its
children are.** The walk leaves a node's children out where the node excludes its subtree and
where its paint is poisoned (`presents_children`, `semantics.rs:773`, ADR-0478 §4: such a node
"keeps its own semantics node"). `before_children` and `after_children` are appended outside
that test today (`:958`, `:1084`, the test at `:971`), and `among_children` is appended
outside it too: where the children are not presented, every entry is appended in list order,
in the place the children would have had. A paragraph whose paint panicked so reads its whole
text and none of its chips, and so does a host that excludes its subtree. A rule that dropped
the list with the children would make a paragraph lose the text around a chip when it gained
one.

The list is a third key namespace (`RegionPlacement`,
`pipeline/owner/semantics/regions.rs:20`), and the readers of both lists today read the three
in that order: the callbacks kept (`semantics.rs:937`), the check that a region hosts its runs
(`debug_assert_hosted_runs`, `:1240`) and the test that everything lies inside the node's clip
(`:955`). The type is `flui-semantics`' and the walk `flui-rendering`'s; the paragraph change
builds both, with `regions_among_children_are_read_between_them` in `flui-rendering`'s tests.
An inline child is kept or walked as any child is (ADR-0483 §2): the regions are formed in the
paragraph's own walk, and an unchanged child's nodes are taken at its slot.

A paragraph whose span tree contains a measured placeholder reads by regions, as one that
routes links does (`RenderParagraph::reading`): it is a boundary whose children
form their own nodes, where a paragraph with neither sets one label (`:1238`). The test reads
the span tree and nothing of the layout, as the two tests it joins do on `main` (`:401`,
`:402`), so the form does not change with the width: a paragraph whose one chip an ellipsis
hides at a narrow width keeps its regions and their nodes, shows no child (§5), and has the
same nodes when the window is wide again. A rule that read what the layout shows would trade
the regions for one label at each such width and take assistive focus with them.

- The text is cut after each measured placeholder's character, beside the cuts a link and an
  accessibility override make today. Each piece is a region of `among_children` whose
  `before_child` is the number of measured placeholders before its first byte, so the text up
  to a child's character is read before that child and the rest after it.
- **A paragraph that reads by regions authors every region in `among_children`,** with a child
  or without: one that only routes links writes `before_child` 0 for each, where it fills
  `before_children` today (`paragraph.rs:1196`). The first child a paragraph gains so moves no
  region into another namespace, and no node changes its identity for it.
- **A region's key is ADR-0282's:** a text stretch, the piece that stands for a link (below) or another of its, each
  counted in text order (`RegionIdentity`, `paragraph/links.rs:505`, the stretch's count at
  `:439`). The cut after a placeholder ends a stretch, so a child inserted into the text
  renumbers the stretches after it, as a link inserted there does on `main`: the nodes of
  those stretches are new nodes, and assistive focus on one of them is lost with the edit of
  the span tree. The runs they host keep their identities, since a run is matched by its text
  with the runs published before (ADR-0487). A placeholder the layout hides keeps its cut, as a
  hidden link keeps its region (ADR-0503 §5), so cutting a line renumbers nothing.
- A region's label is its spoken text. `InlineSpan::to_semantics_text` yields nothing for a
  placeholder, where it yields U+FFFC today (`text_spans.rs:163`), so no label holds the
  replacement character. A piece with no spoken text and no link publishes no region; a link
  that holds only a placeholder publishes its region, named by its span's label (§8).
  Whether a text is read, and by one label or by regions, is one answer (`reading`), which the
  configuration, the regions and the runs go by: a text that routes a link or embeds a child is
  read by regions also where it says nothing.
- **The pieces with words are the link, where any of them shows.** An avatar beside a name is one
  link, read by the name, and the piece with the avatar is none beside it. Words that are cut name
  nothing: where every piece with words is left out, stands behind the ellipsis or is clipped away,
  each piece that shows is a link, so the avatar that is left is reached as it is tapped, by the
  name its author gives it (§8). A space of the words that hangs on the last line shown is one that
  shows, as it is for the focus. The link's own key goes to the first piece that is a link, and
  where none shows to the first with words.
- **In a control.** The paragraph is a boundary with children of its own, as one that routes links
  is on `main`. A control that merges what is below it (`MergeSemantics`, a tab) takes its
  words and those of its children into its name, and keeps no node of theirs. One that does not (a
  button) keeps the paragraph's nodes below its own and is named by them, as a button, a link and a
  menu item are named by their contents.
- **Silenced words.** A selectable paragraph whose words every span silences publishes no runs, so
  its text is no text of the document; its children and its links are read. One that holds children
  alone, or a link around a box of a stated size alone, has no
  words to silence and is published.
- A child's nodes are attached by its slot, so a child that publishes none moves nobody, and a
  hidden child is not visited (§5).
- An inline child that carries a reading rank of its own is ordered by it, as any sibling is
  (ADR-0575 §1). Under a node that makes document selections the walk orders its children
  by their boxes (`in_reading_order`, `semantics.rs:1547`), regions and children alike.
- The runs a selectable paragraph publishes (ADR-0214) cover its text without a gap
  (`TextContent::try_new`, `crates/flui-semantics/src/text_content.rs:377`), so a placeholder
  is one character of a run of its own, whose rectangle is its box. The region that ends with
  the character hosts that run (ADR-0282), and such a region is published with no label when
  it holds nothing else. A hidden placeholder's character is in the range its ellipsis stands
  for, with the text hidden beside it (`TextPainter::hidden_text`,
  `crates/flui-painting/src/text_painter/paint.rs:160`).
- A selection across a placeholder includes it, and the text a selection area copies leaves
  the placeholder's character out. A U+FFFC a span's own text holds is copied, as §1 makes it
  text. What stands at the placeholder is the next rule's.

**A text nested in a paragraph is selected at its place.** Under a `SelectionArea` every
`Text` joins the area as a text of its own (`SelectionMembership::follow`,
`crates/flui-widgets/src/text/selection_area/membership.rs:29`, called at `text.rs:432` and
`:436`), and a `Text` inside a chip does too. On `main` the area knows a flat list
(`SelectionRegistry.entries`, `selection_area/mod.rs:1155`) and three of its rules fail for
a paragraph P that reads "Hello, [Ada], look" with a paragraph Q below it:

| On `main` | With a `Text` in the chip |
|---|---|
| `joined` puts a line break between two texts (`mod.rs:898`, the break at `:907`) | P to Q copies "Hello, , look", a line break, "Ada", a line break and Q's text: the name leaves its sentence |
| `covered` takes the texts ranked between the two ends, by `(rank, byte)` (`:849`, the comparison at `:860`) | a selection whose ends are both in P covers P alone: the chip's text is neither highlighted nor copied |
| `position_at` takes the nearest text and, of two at the same distance, the first (`input.rs:375`, `min_by` at `:407`) | a pointer over the chip's text is at distance zero from P and from the chip's text, and P answers |
| the publication lists a document's texts and does not look below a text (`texts_beneath`, `crates/flui-semantics/src/tree.rs:778`, the `continue` at `:797`), and the area leaves out a text the publication does not list (`reading_order`, `mod.rs:986`) | with semantics on, the chip's text is in no order and cannot be selected |

A nested text is selected, highlighted and copied where it stands in its paragraph, with no
line break on either side of it.

```rust
// crates/flui-widgets/src/text/selection_area/order.rs, and ScopeData in mod.rs
/// The text an inline child stands in, and the child's ordinal among that text's measured
/// placeholders.
#[derive(Clone, PartialEq)]
struct InlineHost { text: SemanticsAnchor, ordinal: PlaceholderOrdinal }

pub(super) struct ScopeData {
    registry: Option<Rc<SelectionRegistry>>,
    color: Color,
    /// Set by a `Text` around each inline child it mounts.
    host: Option<InlineHost>,
}
```

- **Who names the host.** A `Text` that belongs to an area wraps each inline child it mounts
  (the `children` hook, §8) in the area's scope (`SelectionScope`, `mod.rs:1247`, `ScopeData`,
  `:1254`) with itself and the child's ordinal as the host. A `Text` anywhere below reads the
  host where it reads the registry, in `follow`, and its entry keeps it
  (`SelectableEntry`, `:1208`). The scope notifies when the host or the ordinal changes
  (`update_should_notify`, `:1294`), and `follow` runs again from `did_change_dependencies`
  (`text.rs:436`), so a chip inserted before another moves the ordinal in the entries in the
  build that inserts it. A text under `SelectionContainer::disabled` joins nothing, in a chip
  as elsewhere. A `RichText` joins no area (`mod.rs:13`) and names no host: a `Text` in one of
  its chips is a text of the area's own, as on `main`.
- **Where it stands.** The area keeps, beside the text an entry shares with its paragraph
  (`:1211`), the byte of each placeholder's character and the ordinal of each measured one
  (`placeholder_offsets`, §2), set in the one call that sets the text
  (`SelectionMembership::set_text`, `membership.rs:73`, from `text.rs:351`). A nested text
  stands in the character of its host's placeholder: after the position before that
  character and before the position after it. With the chip's character at byte `k` of P and
  N the chip's text, `P:k < N:0 ≤ N:len < P:k+3`. Two texts under one placeholder keep the
  order `main` gives two texts.
- **What is shown has one owner.** A text of the area is presented where its content shows it:
  no render object above the text, up to that content and with it, leaves its subtree out of
  semantics or has a paint that panicked, and each shows the child
  the text is in (`PipelineOwner::presents_to_semantics`, in `flui-rendering`). Every paragraph on
  the way up answers for its own placeholder, whether it is a text of the area or a `RichText`,
  and by the record paint and the semantics walk read (§5). A text whose words are silenced is not
  presented either (`RenderParagraph::is_document_text`). While semantics is on the last
  publication is the answer, and an empty paragraph, which publishes no node, is asked for in the
  tree. The walk that forms the publication asks each render object the same and leaves out more: a
  child the last layout did not place or whose place is not finite, what a clip leaves nothing of,
  and what stands before a sibling that blocks it (`blocks_previous_siblings`). A dialog over the
  page keeps the reader out of it and hides nothing of it, so only what stands inside the area is
  asked for its children. Where a text is shown is its lines within the clip of every paragraph
  around it. Both are derived at
  each read (`shown.rs`), and the order, the copy, the pointer and the keys read no other answer.
- **One order.** `reading_order` (`mod.rs:986`) orders the texts that have no host as on
  `main` and lists each nested text after its host, by ordinal, under the text that has a place in
  the order: a presented text whose host has none, as one its author silenced, is a text of the
  area's own. A nested text that is not presented keeps its place, so an end of the selection in it
  is still one place of its host, and takes no other part: it is not copied, no pointer finds it,
  and no key steps into it. A text with no host that is not presented has no place, and a selection
  with an end in it covers nothing until it is presented again. Each text keeps the part it has
  until then, for when the page is back; a text that joins meanwhile is given one with the next
  change of the texts or of the selection. `Ordered` (`input.rs:125`) carries
  the host's place in the order, the placeholder's byte and whether the text is presented. One
  function compares two positions by that rule, and the two places that each compare `(rank, byte)`
  today call it: `covered` (`mod.rs:860`) and `compare` (`input.rs:474`). With semantics on, the
  order is still the publication's: `texts_beneath` looks below a text for the texts nested in it,
  where it stops today (`tree.rs:797`), so `document_texts`
  (`crates/flui-semantics/src/owner.rs:1202`) lists a nested text after its host. The node of a
  nested text is among its host's regions (above), so the publication's order and the area's are
  one.
- **`covered`** gives each text its part between the two ends in that order. An end inside a text
  nested in T counts, for T, as the edge of that placeholder away from the selection: after the
  character for the earlier end, before it for the later one. A selection from P to Q, or between
  two bytes of P on either side of the chip, so covers the chip's text whole. An end in a chip that
  an ellipsis comes to hide stands at the chip's placeholder in the same way: the selection is
  where it was, the listener hears nothing, the copy is what of it is presented, a touch handle of
  that end hangs from the chip's place, and the chip's text is highlighted as before once there is
  room for it. The document selection published to
  assistive technology names no text the publication leaves out, so it is withheld until then.
- **The highlight.** P's part covers the placeholder, and P paints that highlight over the
  chip (§5). A nested text whose placeholder its host's part covers, on a shown line or on one a
  line limit cuts, is given no part to paint, so the chip is tinted once at every width. A nested
  text that holds an end paints its own part, and its host's part stops at the placeholder.
- **A part is kept by what bounds it.** Each side of the part of a text is the text's own edge, a
  byte the selection's end stands at, or the place beside a nested text that holds the end
  (`Bound`, `covered_part.rs`), and the bytes to highlight are derived from that. They are derived
  again in the build that changes the text's words and in the build that moves the nested text's
  ordinal, so an edit of the sentence, or a chip put in before the one that holds an end, moves the
  highlight in the frame it is shown in. An end that stands at a byte stays at that byte, in a text
  with widgets as in one without. An empty text between the ends has a part too, so the words it is
  given are highlighted as they are copied. Where a change can alter which texts lie between the
  ends, as when a text joins the area, a layout puts two texts in another order, a chip moves, or the
  words of a text with chips or of one that has a part change, the parts are given anew after the
  frame, from the order of that frame.
- **`joined`** writes the parts of the presented texts in that order: a line break between two texts
  that have no host, a nested text's part at its placeholder with nothing before or after it, one
  space between two texts that one placeholder of a presented text presents, and no placeholder's
  character. P to Q copies
  "Hello, Ada, look", a line break and Q's text.
- **`position_at`** ranks the presented texts by the distance to where each is shown, then by depth:
  of two texts at the same distance the one nested deeper answers. A pointer over the chip's text
  hits that text, and a pointer over the chip's padding hits P beside the placeholder. A chip on a
  line P's box clips is under no pointer, however far its own box reaches over what is below P.
- **The keys.** A step by character or by word (`input.rs:744` to `:763`) takes the next
  unit in that order: from the position before a placeholder into the first text presented
  there, from a nested text's end to its host after the placeholder, and over a placeholder
  that shows no text as one character. A text that is not presented, as one its author silenced, is
  no stop: what stands in its chips stands, for the keys and the copy, at the placeholder of the
  nearest presented text around it, so a step into that placeholder goes to the first text presented
  there however deep, and a step out of one goes to the next there and then to that nearest text.
  From an end in a text that is not presented the step goes on in the same way, to the next text
  presented at that placeholder or to the side of it.
  Crossing between two texts with no host is the step
  of `main` (`:745`, `:756`). A key to an end of the line and the line steps (`line_edge`, `line_step`)
  read the lines of the text with no host: a moving end in a nested text is taken
  from its placeholder there.
- **A text that leaves.** A nested text that leaves while it holds an end hands the end on
  as any text does (`settle_selection`, `selection_area/mod.rs`): to the edge of what stays
  highlighted, which is its host's part beside the placeholder. A host that leaves takes
  its nested texts with it.
- **A field's chip joins no area.** A field owns the selection of its own text and is no text
  of the area (it follows none), while a `Text` in one of its chips would read the area's
  scope around the field and join as a text of its own, copied without the text beside it. So
  the field mounts its inline children under `SelectionContainer::disabled`, and with
  semantics on a text the publication lists below the field's node has no entry in the area
  and is left out.

**Against Flutter 3.50.4.** Flutter cuts a paragraph's text into one selectable fragment for
each stretch between two placeholder characters (`_getSelectableFragments`,
`rendering/paragraph.dart:509`), each with a selection of its own, and gives each `Text` a
container that holds its fragments and the selectables nested in its widgets
(`_SelectableTextContainerDelegate`, `widgets/text.dart:1005`). The container finds their
order by comparing their rectangles on screen within three pixels (`_compareScreenOrder`,
`:1242`, the threshold at `:1003`), finds a nested text under the pointer in a first pass over
the nested boxes (`:1028`), and its copy joins every selectable with nothing, two paragraphs
included (`widgets/selectable_region.dart:2840`, the write at `:2850`). FLUI keeps a
paragraph one text with one selected range and a selection two ends, so there are no
fragments to keep in step with the spans. A nested text's place is its ordinal, which the
span tree states, where Flutter reads it back from geometry: a chip that a baseline moves by
more than the threshold, or one on a wrapped line of right-to-left text, has its place
here by construction. And the copy has a line break between two paragraphs and none inside
one.

In a field the positions are the value's:

- The field's semantics value and the editable's plain text keep one U+FFFC for each
  placeholder (`field_view.rs:234`, `editable.rs:613`). Assistive technology sets a selection
  in the bytes of the published value (`field_semantics.rs:80`), so the value, the runs, the
  store and the platform count the same positions, and the character is the one the
  platforms' own text models give an embedded object (§10).
- The field mounts each child a content builds as a merge boundary (`Semantics::merge_boundary`,
  ADR-0214 §3), so a chip is a node of its own under the field's node, in ordinal order, and its
  label joins neither the field's label nor its value. It is one under a `MergeSemantics` around
  the field and its label too, where a container would be absorbed: the merged node would be named
  after the chips, and its click could be the removal of one. The editable authors no regions, so
  nothing is interleaved.
- **A value set by assistive technology is a user's edit, and one step of the history.** The user
  did not open another document, so the action (`on_set_value`, `field_view.rs`) is the controller's
  range replace over the whole range, and not its `set_text`, which begins a new history and would
  take every undo step of the field with it, and with them the only way back to a chip the set
  removed. The composition ends first, as before a paste (`field_semantics.rs`), so what was
  composed is
  a step of its own and an undo of the set brings it back. §9 narrows it like any other write, the
  history records what it changed as one step (§10), and one undo
  takes it back, chips and their ids included. A set to the text the field holds changes
  nothing and records no step: the action compares first, as `set_text` does
  (`controller.rs:685`). It is performed for every text: a set to the old value less a word
  keeps every chip, one that leaves a chip's character out removes that chip, and one that
  brings no U+FFFC removes them all. This record refuses no set. A replacement of the
  selected text (`on_replace_selected_text`, `field_view.rs:256`) is a range replace like a
  typed one.
- An obscured field publishes its mask and no child (§11).

### §7 An inline child is not scaled

An inline child reads the ambient text sizing itself, as any widget does. The paragraph applies
no factor to it, and text inside it is sized once. An opt-in wrapper that scales its child for
one font size is not built until an application asks for it.

### §8 A span and the children its placeholders stand for are built together

```rust
// crates/flui-widgets/src/text/inline_content.rs
/// A span tree with the child of each of its measured placeholders, in ordinal order.
pub struct InlineContent { /* span: InlineSpan, children: Option<Rc<[BoxedView]>>: private */ }

impl From<TextSpan> for InlineContent { /* no children */ }
impl From<InlineSpan> for InlineContent { /* no children */ }

pub struct InlineContentBuilder { /* private */ }

impl InlineContentBuilder {
    pub fn new() -> Self;
    /// Appends text in the current style.
    pub fn text(&mut self, text: impl Into<SharedText>) -> &mut Self;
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
    /// Appends `span` as authored, with its text, style, link, cursor and label, and what
    /// `fill` appends as its children, after the children it has.
    pub fn nested(&mut self, span: TextSpan, fill: impl FnOnce(&mut Self)) -> &mut Self;
    /// The content appended so far. It leaves the builder empty.
    pub fn build(&mut self) -> InlineContent;
}
```

Every method takes the builder by `&mut`, `build` included, so a chain on a temporary and a
builder filled in a loop both compile: `InlineContentBuilder::new().text("a").build()`, and
`for word in words { text.text(word); }` before `text.build()`. A `build(self)` would refuse
the chain, whose last link is a `&mut` (E0507). A `fill` closure appends through the builder it
is handed and returns nothing: `text.styled(bold, |text| { text.widget(Chip::new("Ada")); })`.

`Text::rich` (`text.rs:137`) and `RichText::new` (`rich_text.rs:65`) take
`impl Into<InlineContent>`, so a call that passes a `TextSpan` compiles as it does today.
`widget` emits the placeholder and appends the child in one call, so the two counts agree for
what `text`, `widget`, `widget_aligned`, `styled` and `nested` append. `span`, the span
`nested` is handed and the two `From` conversions take a tree as authored and add no child: a
tree that holds a `PlaceholderSize::Measured` placeholder and comes in through them has more
measured placeholders than children, and its layout is §4's `PlaceholderCount`, with the
failure path of §12. That error is the contract for a measured placeholder made by hand.
`InlineContent` has no constructor that pairs a tree with a list of children.

**A widget inside a span that is more than a style.** A link, a cursor and a spoken label are
fields of `TextSpan` (`text_spans.rs:272`), and a link and a cursor cover the span's children
(`:268`). `nested` takes the whole span, so a widget stands under any of them:
`text.nested(TextSpan::default().with_link(profile).with_semantics_label("Ada's profile"),
|link| { link.widget(Avatar::new(ada)); })`. `styled` is `nested` with a span that sets a
style alone. Without `nested` the builder could style the span around a widget and nothing
else, and §5's child inside a link could not be written.

**A link that holds only a widget is a link.** On `main` a link counts where it covers some
text (`TextSpan::link_covers_text`, `text_spans.rs:402`), so a link around one icon would take
no index and route nothing. The test becomes `link_covers_content`: a link covers its own
text, a descendant's text and a descendant placeholder, fixed or measured, with no other link
set in between. The placeholder's character is in the link's run, so the link is tapped,
hovered and focused over the box: a tap the child does not take is the link's (§5), the
pointer cursor shows over the box, and the focus ring goes round it. Its region is published
though it has no spoken text (§6) and is named by the span's `semantics_label`: the label of
a link span with no text of its own is its region's label. On `main` a label stands in place
of the span's own text alone (`paragraph/links.rs:245` to `:251`), which for such a span is
no text. A link around a widget with no label is a link nothing names, as an icon button
without one is: the builder cannot require it, since the label may be the child's own.

**Who mounts the children.** `Text` is one element that owns its paragraph: a render view
with state whose render object is `RenderParagraph` (`text.rs:397`), and such a view builds
one child (`RenderViewState::child`, `stateful_render.rs:131`). The paragraph change gives
`RenderViewState` a `children` hook beside it, which the element mounts in order where it
reads the one child today (`element/stateful_render.rs:173`); `Text` answers it from its
content's child list, and a text without one mounts as on `main`. `RichText` is a render view
without state and visits its children as child views (`RenderView::visit_child_views`,
`crates/flui-view/src/view/render.rs:839`), which the element asks for only when
`has_children` answers true (`render.rs:827`, `crates/flui-view/src/element/behavior.rs:1429`).
A text that routes links is the same content under `LinkedText`
(`crates/flui-widgets/src/text/linked_text.rs:124`). `InlineSpan` stays in `flui-painting`
and holds no view.

**A text with children and the comparison of views.** `Text` is compared with the view it
replaces and is not rebuilt when equal (ADR-0412; its equality at `text.rs:275`), and a
compared view compares everything its build reads. A child view has no equality, so two
contents are equal only where they hold the same child list, by the list's identity, as two
texts' links are compared (`text.rs:284`). A `Text` rebuilt with children built anew is so
never equal to the one it replaces and is rebuilt, which is right, since nothing says its
children are the same; a `Text` with no child compares as on `main`.

Every name these changes add to a catalog root is accounted for under ADR-0409, or
`every_catalog_export_is_shown_or_classified` fails. `InlineContent` and
`InlineContentBuilder` are shown by a story of the gallery's rich-text page
(`examples/gallery/src/pages/widgets/text/rich_text.rs`). `EditingText`, `EditingSnapshot`,
`EditingPlaceholder`, `EditingSegment`, `PlaceholderId`, `PlaceholderHandle`,
`PlaceholderContent` and the two
errors are not views and are classified under `support` in `examples/gallery/coverage.toml`,
beside `TextEditingController` (`:356`). A story of the editable-text page shows a field with
chips: it inserts one, removes one by the chip's own button and undoes that, and it is the
caller `insert_placeholder` and `remove_placeholder` have in the workspace. Each of the three
changes carries its `changelog.d` fragment: the painting change's lists the span types it
breaks under `Changed`.

### §9 The editing value is the text and its placeholders with their content, changed by two methods

```rust
// crates/flui-widgets/src/text/editing_text.rs
/// What a placeholder of an editing value stands for: the application's data for it, and
/// the child the field shows in its place.
pub trait PlaceholderContent: Any {
    /// The child that stands at `placeholder`.
    fn build(&self, placeholder: PlaceholderHandle) -> BoxedView;
}

/// A placeholder of an editing value. Minted by `insert_placeholder`, with the content it
/// names from then on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PlaceholderId(NonZeroU64);

/// A placeholder as the field that shows it hands it to the child: its id, and the way to take
/// it out of that field's value while the field takes edits. It does not keep the controller
/// alive.
#[derive(Clone)]
pub struct PlaceholderHandle {
    /* id: PlaceholderId, controller: a weak one, the field's enabled and read-only cells and what
       they said when the handle was made; private */
}

impl PlaceholderHandle {
    pub fn id(&self) -> PlaceholderId;
    /// Whether the field takes edits now: it is mounted, enabled and not read-only (§11).
    pub fn takes_edits(&self) -> bool;
    /// `TextEditingController::remove_placeholder` of the field's controller (§10). False where
    /// the field takes no edits, the value no longer holds the placeholder or the controller is
    /// gone.
    pub fn remove(&self) -> bool;
}

/* The id, the same field and controller, and whether the field took edits when each was made. */
impl PartialEq for PlaceholderHandle { }
impl Eq for PlaceholderHandle {}
impl fmt::Debug for PlaceholderHandle { /* the id */ }

/// A field's text and the placeholders it holds, each with its content.
#[derive(Clone, Default)]
pub struct EditingText {
    /* text: String,
    placeholders: Vec<Placeholder>, the offset, the id and the content of each: private */
}

impl PartialEq for EditingText { /* the text and the ids */ }
impl Eq for EditingText {}
impl fmt::Debug for EditingText { /* the text and the ids */ }
impl From<String> for EditingText { /* no placeholder */ }
impl From<&str> for EditingText { /* no placeholder */ }

impl EditingText {
    pub fn as_str(&self) -> &str;
    /// Replaces the bytes of `range` with `text`. A placeholder of the range stays where
    /// `text` hands its character back, and goes otherwise.
    pub fn replace(&mut self, range: Range<usize>, text: &str) -> Result<(), EditRangeError>;
    /// Writes one U+FFFC at `at` and records `content` for it under a new id.
    pub fn insert_placeholder(
        &mut self,
        at: usize,
        content: impl PlaceholderContent,
    ) -> Result<PlaceholderId, InsertPlaceholderError>;
    pub fn placeholder_at(&self, byte: usize) -> Option<EditingPlaceholder<'_>>;
    /// The placeholder `id` names, where the value holds it.
    pub fn placeholder(&self, id: PlaceholderId) -> Option<EditingPlaceholder<'_>>;
    /// The placeholders, in text order.
    pub fn placeholders(&self) -> impl ExactSizeIterator<Item = EditingPlaceholder<'_>> + '_;
    /// The text cut at each placeholder.
    pub fn segments(&self) -> impl Iterator<Item = EditingSegment<'_>> + '_;
    /// The text of `range` with each placeholder's character left out.
    pub fn text_without_placeholders(&self, range: Range<usize>) -> Result<String, EditRangeError>;
}

/// One placeholder of a value.
#[derive(Clone, Copy)]
pub struct EditingPlaceholder<'a> { /* private */ }

impl<'a> EditingPlaceholder<'a> {
    /// The byte offset of its U+FFFC.
    pub fn offset(&self) -> usize;
    pub fn id(&self) -> PlaceholderId;
    /// Its content as the type it was inserted as; `None` where it is another type.
    pub fn content<C: PlaceholderContent>(&self) -> Option<&'a C>;
}

pub enum EditingSegment<'a> { Text(&'a str), Placeholder(EditingPlaceholder<'a>) }

/// A value as a controller held it: shared, read-only, cheap to clone.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EditingSnapshot { /* private */ }

impl Deref for EditingSnapshot { type Target = EditingText; }
impl From<EditingText> for EditingSnapshot { /* the one holder of the value */ }
impl From<EditingSnapshot> for EditingText { /* the value where nothing else holds it, a copy otherwise */ }
```

The invariant: the list is sorted by offset with no offset twice, each offset is the byte
offset of a U+FFFC of the text, no id is in it twice, and an id names the content it was
minted with. `replace` and `insert_placeholder` are the only public writers, and the fields
are private.

`replace(range, text)` never changes the text it is given: afterwards the value's text is the
old text with the range's bytes replaced by `text`, whatever `text` holds. An offset outside
the text or inside a character is `EditRangeError`, not a clamp and not a panic. What becomes
of the placeholders is decided in three steps, the same for every caller:

1. **The stretch.** The write is narrowed to the stretch of its range that `text` changes.
   The longest start the range's old text and `text` share is left as it is, and then the
   longest end the rest of each shares, on whole characters: the narrowing of
   `TextEdit::between` (`crates/flui-foundation/src/text/edit.rs:19`), taken over the range. A
   placeholder outside the stretch keeps its id and moves by the change in length. So a write
   of a whole value, by `set_text`, by assistive technology or by a journal replay, reaches
   only the placeholders where the text differs, as a host that diffs a new value reaches
   only them on `main` (`text/ime.rs:82`).
2. **A stretch the text does not place.** Text that is only taken out, and out of repeated
   text, could have been taken out at more than one place: taking the shared end first gives
   another stretch than taking the shared start first. The text does not say which
   placeholders the write covered, so the stretch of such a write runs from the start of the
   first place to the end of the last, and holds every placeholder any reading covers, one
   that stands between the two ends included. Two adjacent chips of which a new value keeps
   one U+FFFC are this case, and so is a value from which a chip and the text up to the next
   chip are gone. A write that also puts other text in changes one place, and one that only
   adds text covers no placeholder wherever it is read.
3. **The count.** The U+FFFC characters of the stretch, placeholders and plain characters
   alike, are counted against those of the text that replaces it.
   - **The numbers agree.** The n-th U+FFFC of the new text is what the n-th of the stretch
     was: a placeholder with the same id, or a character. A write that hands a chip's
     character back among other words keeps the chip, as when a reconversion changes the
     words on either side of it.
   - **The numbers differ.** Every placeholder of the stretch is removed, and every U+FFFC
     of the new text is a character, as in a span (§1). A deletion, a typed replacement and
     a paste over a chip are this case. So is the widened stretch of step 2 that held two
     chips and keeps one U+FFFC: text does not say which of the two it kept, and the wrong
     answer leaves one chip under the other's id.

A writer that knows more than the text passes a narrower range, and the three steps read only
inside the range they are given. The web and Android hosts place an edit inside a run of
equal units by the caret (`diff`, `text/ime.rs:82`, called at `text/web.rs:368` and
`text/android.rs:556`), so a backspace after the second of three adjacent chips arrives as a
replace of that chip's character alone and removes that chip. The same deletion made by
writing the whole value has no caret, and step 2 removes the three.

Equal numbers are read as the same characters in the same order, which text cannot prove. A
paste whose text holds one U+FFFC over a selection that holds one chip and other text keeps
that chip at the pasted character, and a write that names two chips' characters in the other
order leaves the two ids in their old order. Neither adds a placeholder. One writer reorders its
range: Ctrl+T in a field on macOS and iOS swaps the characters around the caret. Of a chip and a
character the one U+FFFC says where the chip went, and of two chips neither moves and neither does
the caret (`transpose`, `apple_keys.rs`). The rules that read less into a write are options 11 to 14.

The steps add no id: a placeholder that is in the value after a `replace` was in its range
before, with the same id and in the same order, so the invariant holds. A U+FFFC that a paste,
an input method or `set_text` brings beyond those of its stretch is a character, shown as its
font draws it.

**A placeholder carries what it stands for.** An application that puts a recipient into a
field has data for it (a name, an address) and a child to show (a chip). Both are one value
of the application's own type, given to `insert_placeholder` and held in the list beside the
id:

```rust
struct Recipient { name: String, address: String }

impl PlaceholderContent for Recipient {
    fn build(&self, placeholder: PlaceholderHandle) -> BoxedView {
        BoxedView::new(RecipientChip::new(self.name.clone(), placeholder))
    }
}

controller.insert_placeholder(Recipient { name, address })?;
// To send the message:
for placeholder in controller.value().placeholders() {
    if let Some(recipient) = placeholder.content::<Recipient>() { /* its address */ }
}
```

- **It lives as long as something can show its chip.** The content is behind an `Rc` that
  the value holds, each step of the history that removed or inserted the chip holds (§10),
  and every other holder of the handle holds with the value (§10). It is dropped when the
  last of them lets go. The application keeps nothing by id, so it has nothing to delete
  when a chip leaves the value and nothing missing when an undo brings one back: there is no
  moment at which "this id will not return" has to be told, because nothing waits for it.
- **A listener finds it.** `insert_placeholder` stores the character, the id and the content
  in one edit and notifies after it (`app_edit`, `controller.rs:1171`), so a listener that
  reads `value()` inside that notification finds the new placeholder with its content. The
  id the call returns afterwards is for later calls and is not needed to read the chip.
- **The id is the chip's name in the field, not a key to data.** Two chips may hold equal
  content, so the field keys each child by its id (§11). The id comes from a mint private to
  the module,
  `static NEXT_PLACEHOLDER: AtomicIdMint<NonZeroU64>`, the form
  `crates/flui-interaction/src/focus/focus_scope.rs:30` uses and ADR-0097 allows, and not
  from the address of the `Rc`, which a later content can be given again. The mint is the
  process's and not a controller's, because a value is edited before it has a controller. An
  exhausted mint is a typed error: the value is unchanged and the content is dropped with
  the error.
- **A chip acts on its field through the handle it is built with.** `build` receives a
  `PlaceholderHandle`, made by the field that shows the chip, and a chip's remove button calls
  `placeholder.remove()`. The handle holds the controller's two `Rc`s (`controller.rs:352`)
  weakly. A content that kept a clone of the controller for that call would close a cycle,
  since the controller holds the value, the value the content and the content the
  controller, and none of the three nor the history would ever be freed. A handle a child
  keeps closes none, and after the controller is gone it answers false. It also names the
  right field: after `b.set_value(a.value())` the chip in b is built with b's handle, where a
  controller kept in the content would remove from a. A chip's view compares the handle, so
  one moved to another controller is rebuilt.
- **Equality and `Debug` read the text and the ids.** An id is minted with its content, no
  method changes the content of a placeholder, and `build` takes `&self`, so two values with
  the same text and the same ids hold the same contents. The content so needs neither
  `PartialEq` nor `Debug`, and a comparison never calls application code.
- **A copy shares the contents.** `Clone` copies the text and the list and counts one more
  holder of each content. Two values may so hold one id, and both then hold the one content
  it names. An id is a key among one field's children and nothing else, so nothing reads one
  record for two chips. `value()` hands out an `EditingSnapshot`, which shares the
  controller's value read-only, and `set_value` takes one: `b.set_value(a.value())` shows a's
  chips in b, and the two controllers share one value until either is edited. The owned
  value an application edits is `EditingText::from(snapshot)`, the value itself where nothing
  else holds it and a copy otherwise. No method joins two values, so no id is in one value
  twice. A value made from a string has no placeholder.
- **No bound for a thread.** Every holder of the value is on the owner thread: the
  controller is an `Rc<RefCell<_>>` (`controller.rs:354`), the handle an `Rc`
  (`EditingSnapshot`), and the store an input session runs in holds `Rc`s and `RefCell`s
  (`text_store.rs:221` to `:228`). The content is so `Rc<dyn PlaceholderContent>` with no
  `Send` and no `Sync`, the form ADR-0323 §1 gives state its owner thread alone touches, and
  an application's content may hold an `Rc` or a signal of its own.
- **No serialized form.** The value and its handle have none: a platform
  reads text, and the journal replays text (`journal/store.rs:474`). An application that
  stores a draft writes `segments()` in a form of its own, the text and its own content
  types, and builds the value again with `insert_placeholder`.
- **Content does not change in a value.** A chip whose data changes is a new content:
  the application removes the placeholder and inserts another, or its content holds a signal
  that the child it builds reads. A content that reads a shared cell in `build` shows the old
  data under a field that compares equal, the case ADR-0412 names for any compared view.
- **Its `Drop` is application code,** and §12 says where it runs.

Finding the placeholder at an offset is a binary search of the list. A `replace` reads its
range and its text for the stretch and the count and shifts the entries after the range, so
an edit before k placeholders costs O(k) on top of the string's own move of the bytes after
it, with no allocation of its own (the Targets rows). A typed key has an empty range and one
character to read. A field holds tens of chips, and the string's move is the larger cost.

`text_boundaries` (`crates/flui-painting/src/text_boundaries.rs`) answers every U+FFFC as a
grapheme and a word of its own, with a boundary on each side whatever stands beside it. UAX #29
joins a following combining mark or joiner to it (GB9) and a preceding prepended mark before it
(GB9b), which would let the caret skip a chip and a backspace take a chip with an accent. The
rule is in the one module every caret, mask and published position reads, so no caller holds
it. It is what keeps ADR-0416 §6's promise for a box, since Parley makes a box a grapheme of
its own (`analyzer.rs:126`), and §3 makes the shaper agree for a U+FFFC with no box.
ADR-0416 §6, the module's documentation and `crates/flui-painting/ARCHITECTURE.md:27` say the
boundaries are ICU4X's segmenters'; with this record they are those segmenters' with this one
tailoring.

### §10 Every holder of a field's value is one shared handle

Every holder of a field's value holds an `EditingSnapshot`: a clone counts one more holder and
copies nothing, and an edit copies the value once when another holder keeps the older version,
the rule `main` had for a shared string (ADR-0492 §6). Its `replace`, private to the crate, is
`EditingText::replace`, and copies the text and the list when another holder shares them. The
holders are the ones of that string: `ControllerInner.text`, `SessionWrite.text`, the history's
text (`EditHistory.text`), the `original` a lock of the store opened with and the change owed to
`on_changed` (`Owed.change`). A lock's working copy is the text alone until the lock is released
(below). `EditingSnapshot` is also the public face of the value.

The field's view is no holder either: it hands the render object the text and the offsets of the
placeholders (`EditableTextRenderView`, `field_view.rs`), and their contents only build children.

What the store told the platform is no holder: the record of what was last reported and the
snapshot a publication freezes (`PlatformText`, `text_store.rs`) are the text alone. A platform's document
has characters and no placeholder, so nothing of a value is read there, and a field no input method
is attached to reports nothing: a value kept there would keep the contents of chips the field let
go for as long as the field is mounted.

The controller's writes are the ones of `main`, each a `replace` of a range: the selection's
deletion and replacement, an insertion, and `set_text`, which assigned a new text and is a
`replace` of the whole range, so §9 narrows it. With the text the value already holds it is a
no-op. A session's edits arrive as range replacements (`Doc::replace`), and the store makes one
`EditingText::replace` of the writes of a lock that touch (below), so a placeholder outside
what a session wrote keeps its id through the session and through the write-back
(`write_session`), and one inside it stays or goes by §9 for that replace. A journal replay
restores a document by one replace of the whole range
(`crates/flui-native/src/journal/store.rs:474`), which §9 narrows the same way.

```rust
impl TextEditingController {
    pub fn with_value(value: impl Into<EditingSnapshot>) -> Self;
    /// The value as it is now, shared and read-only.
    pub fn value(&self) -> EditingSnapshot;
    pub fn set_value(&self, value: impl Into<EditingSnapshot>);
    /// Replaces the selection with a new placeholder that stands for `content`, and leaves
    /// the caret after it.
    pub fn insert_placeholder(
        &self,
        content: impl PlaceholderContent,
    ) -> Result<PlaceholderId, InsertPlaceholderError>;
    /// Removes the placeholder `id` names and leaves the caret where it stood: one edit, and
    /// one step of the history. False where the value does not hold it.
    pub fn remove_placeholder(&self, id: PlaceholderId) -> bool;
}
```

`insert_placeholder`, `remove_placeholder` and `set_value` are application edits: each ends
the composition and advances the generation (`app_edit`, `controller.rs:1171`), so a session
that opened before one is dropped by `write_session` as for any other application edit. The
first two are steps of the history, as an insertion and a deletion are on `main`. Identity
and content are read from `value()`, never by counting characters in a string.
`remove_placeholder` is what the handle a chip is built with calls (§9), and the remove button
of the gallery story's chip is its caller (§8).

**Which writes the field's undo takes back.** A write is a step of the history where the
controller's write hook hears it (`written`, `controller.rs:170`): a key, a paste, a cut, an
input session's result and a value set by assistive technology (§6). `set_text` and
`set_value` are not steps. Each begins a new history, as `set_text` does on `main` (`:692`):
the application says the field holds another document, and the steps of the old one do not
apply to it. A chip such a write removes is so gone for the field: no undo, by chord or by
menu, brings it back. An application that may want the old value again reads `value()`
before it writes and sets that snapshot again: it holds the chips with their ids and their
contents.

**The history restores values.** A step holds the stretch an edit removed and the one it
inserted (`Step`, `edit_history.rs:23`), and `undo` and `redo` put one in place of the other
(`:102`, `:117`). Each stretch is held with the placeholders in it, their ids and their
contents, so an undo of a deletion puts a chip back under the id it had and with the content
it had: the child keyed by that id is the chip the user removed, and what it stands for was
never anywhere else. Putting a stretch back is a writer of its own beside `replace`, private
to the crate: the placeholders it restores were removed from this value by the step it
reverses, so no id is in the value twice. A step is found by comparing two values
(`Step::between`, `:132`), and its ends are where the text and the ids both agree, where
they are where the text agrees today. Of three adjacent chips with the second deleted, the
first chip agrees from the start and the third from the end, so the step holds the second
chip alone and its undo puts that id back between the other two. The text alone agrees over
both characters that are left and would place the removal by the selection (`:133` to
`:139`). A change of ids alone is a step for the same reason. A step that holds a placeholder
joins no other, where letters typed or deleted one after another are one step: three chips
deleted by three backspaces come back one with each undo.

**What the history keeps alive, and its bound.** A content lives as long as a step holds it.
The history keeps at most 1000 steps and a megabyte of their text, the newest step aside
(`MOST_STEPS`, `MOST_BYTES`, `:16`, `:20`), and a step's size counts each placeholder it
holds as the size of its list entry. What a content owns on the heap is the application's and
is not measured, so the bound on contents is the bound on steps: a field keeps the contents
of the chips its last 1000 steps removed, and lets each go with the step that held it, when
the step is the oldest and leaves, when a new edit cuts off the steps that could be redone,
and when `set_text` or `set_value` begins a new history.

Three readers of the text as a string, and what each answers:

- `text()` and `committed_text()` (`controller.rs:467`, `:487`) keep the U+FFFC characters:
  they are the text offsets are counted in.
- `selected_text()` (`controller.rs:542`) leaves each placeholder's character out. It is the
  one door text leaves a field through, to the clipboard on a copy or a cut
  (`editable_text/clipboard.rs:113`) and to the primary selection (`claim_primary`, `:273`), so
  the rule is in it and neither caller holds it. What Ctrl+K keeps for Ctrl+Y on macOS
  (`apple_keys.rs`) is text by the same rule (`text_without_placeholders`).
- The editable's plain text (`editable.rs:613`) keeps the characters, as §6 says of the
  value.

A change of ids alone, with the same text, is a change of the value. It comes from
`set_value`, from a chip removed and another inserted at its offset between two reports, and
from an undo of one chip put in another's place.
A session does not make one: writes of one lock that leave a stretch's text as it was change
nothing (below). Each comparison of two documents says what it compares:

| Comparison | Compares | So an id-only change |
|---|---|---|
| The value a lock leaves against the one it opened with (`text_store.rs:604`) | text and ids | does not arise from a session's own writes, and would be written back |
| The last report against the controller (`report_app_changes`, `:511`) | the text, for `changed`, which is all the record of what was reported holds of a value | sends the platform nothing: its document holds characters, and they did not change. No `TextChange` of an empty range is sent |
| `on_changed` (`write_back`, `:638`, `:664`; `EditObserver::around`, `edit_observer.rs:30`, the comparison at `:49`) | the committed value, text and ids | is reported, with the committed text, and the application reads `value()` for the ids |
| A cut that waits for the clipboard (`cut_answer`, `clipboard.rs:135`, the guard at `:150`) | the value and the selection the cut wrote | is another value: the cut deletes nothing |
| The controller's listeners | nothing: every edit notifies them | rebuilds the field from the new value |

`on_changed` hears an id-only change because what an application reads of the value, the
chips and what each stands for, changed when the text did not move.

**The writes of one lock that touch are one replace.** §9 reads one `replace`, and a
controller method is one. Most platform edits are one too: TSF's `SetText`, AppKit's
`setMarkedText` and `insertText`, UIKit's `replaceRange`, and an Android edit are one
`replace` each today (`text/windows/acp.rs:377`, `text/apple/client.rs:759`, `:784` and
`:873`, `text/apple/ios/responder.rs:424`, `text/android.rs:236`), and the web host narrows
the element's new value to the range that changed (`field_change`, `text/web.rs:363`), so
text written back unchanged is no write at all. Two edits are several writes. The Linux host
applies one `done` in the protocol's order: `apply` (`text/linux/text_input.rs:529`) removes
the last preedit, deletes around the selection, inserts the commit and inserts the new
preedit. A text service under TSF may delete a range and write it again in two `SetText`
calls of one lock. Read one write at a time, each deletes a chip in its first write and
brings back a character in its second.

Both run under one lock of the store, which keeps the document the lock opened with
(`original`, `text_store.rs:596`), hands the platform a working copy (`:599`) and writes back
once when the lock is released (`:604`, `write_back`, `:619`). The unit is so the lock, and
the seam holds it for every host:

```rust
// crates/flui-widgets/src/text/replaced.rs
/// The stretches of a session's original that its writes replaced, in text order and no two
/// touching, each with the range it has in the working copy.
struct Replaced { /* private */ }
```

`Doc::replace` (`text_store.rs:193`) writes the working copy's text, as today, and records
its range in `Replaced`: a write whose range overlaps or abuts a recorded stretch widens that
stretch, and a write that touches none adds one. During the lock the working copy is text,
which is all a platform reads of it. When the lock is released the original's list of
placeholders follows each stretch, the last first so that the offsets of the others hold, as
it follows one `EditingText::replace` whose text is what the working copy holds there. The
value that leaves is that list over the working copy's text, the text all those replaces
leave, and it is what is compared with the original and written back. Identity is so decided
once for each place a session wrote, when what the session made of it is known.

- A `done` that deletes around the cursor over a chip and commits the chip's character again
  is one replace that hands the character back, and keeps the chip. The Linux host's `apply`
  stays as it is.
- Two `SetText` calls of one lock over one range are one replace with the text the second
  left.
- Writes of one lock that do not touch stay apart: a chip deleted in one place and a letter
  typed in another are two replaces, and neither counts the other's U+FFFC.
- A range the platform names stays as narrow as it was named: a backspace over the second of
  three adjacent chips is one stretch of that one character (§9).
- A write of nothing for nothing, as an empty marked text or an empty commit is, is no stretch. A
  lock with no stretch leaves the value it opened with, whatever the working copy went through.
- A typed key is one entry, and a lock's writes are few: the list costs nothing a session
  can measure.

What one lock drops and a later lock brings back is still two edits: that chip returns as a
character.

**A composition over a chip.** The composition's origin (`ComposingState.origin`,
`controller.rs:242`; `Doc.origin`, `text_store.rs:118`; the ledger's removed text,
`crates/flui-interaction/src/text_input/composition_ledger.rs:76`) stays a `String`. It is
read to build the committed text (`Doc::committed`, `text_store.rs:150`) and no path writes it
into the value: an input method that cancels writes the old text itself, as a `replace`. So an
input method that marks a range holding a chip, writes marked text that still holds the
character, and commits or cancels keeps the chip at each lock. One that writes marked text
without the character, and ends its lock so, removes the chip then, when its own document
stops holding the character too, and a U+FFFC it writes under a later lock is a character:
the chip returns as a character, and the field's undo of the composition puts the chip back.
The runs owed on devices show whether any host's input method does that.

**The browser's own undo.** The web host's editor is an element with a history of its own,
cleared when script replaces the element's value (`text/web.rs:799`). An undo the browser
performs on that element after a chip was deleted puts the chip's U+FFFC back into the
element, which reaches the store through `field_change` as an inserted character: the field
shows a character where the chip was. The field's own undo (`controller.rs:1033`) restores
the chip. Which of the two an undo chord or the browser's edit menu reaches is not verified
on a device, and is a row the field change owes.

A platform reads the text with one U+FFFC for each placeholder, which is the character each
platform's own text model gives an embedded object: TSF's `TS_CHAR_EMBEDDED` is 65532, U+FFFC
(`windows-0.62.2/src/Windows/Win32/UI/TextServices/mod.rs:15124`), and AppKit's
`NSAttachmentCharacter` is `0xFFFC`
(`objc2-app-kit-0.3.2/src/generated/NSTextAttachment.rs:13`). An obscured field stays protected
(ADR-0090).

### §11 The field builds its children from the value

The field takes `value()` and hands the render object its text with the offsets of its
placeholders; the text has one style, so there are no spans to build. For each placeholder it asks
the placeholder's content for its child (`PlaceholderContent::build`),
with a handle over its own controller (§9), and keys the child by the id. A chip so keeps its
state when another is deleted before it or inserted before it, and when an undo puts it back before
the frame that would have unmounted it. One put back later is a new child of the same content: what
has to outlive the child is the content's. `EditableText` gains no method for it: a field that is
handed a value with placeholders shows them, in every catalog that wraps the field.

- The application supplies no second text and no second list, so a span tree whose text
  differs from the value cannot be made, and a placeholder with no child to show cannot be.
- `build` is application code. It runs in the field's `build`, after the snapshot, with no
  borrow of the controller held (`with_inner` runs its closure under the borrow,
  `controller.rs:1127`, and is not used for it).
- An obscured field masks the value one obscuring character for each grapheme (`obscure`,
  `editable_text/obscuring.rs:55`), a placeholder included, hands the render object that text
  and no placeholder, and builds no content. Offsets count the same positions as in the
  field shown plain.
- **Focus on a chip.** A chip that takes the focus from the keyboard while the field has scrolled it
  away is brought into the field's box, and the field then hands what it shows of the chip to the
  scrollable around it, as any scrollable does (`ScrollReveal::of_control`, `scroll/scrollable.rs`).
  Both kinds of field scroll by the position the widget lends the render object, a field of one line
  sideways (ADR-0485 §2), so one rule reveals in both, and a relayout leaves the field where the chip
  is.
- The caret stands before or after a placeholder and never inside it; beside one it takes the
  line's height, and it can stand after one that ends the text. Backspace removes one whole.
- A press on a chip is a press on the field too: the caret goes to the side of the chip it is
  nearer to. A press that a widget of the chip takes, as its button does, is that widget's: the
  field asks the recognizers under the pointer before its own join (`PlaceholderPress`,
  `text/placeholder_press.rs`), and its tap, double tap and long press stay out of such a press.
  The press selects nothing until it moves out of a tap's reach, and drags a selection from there.
  The button's tap so runs when the press ends, a second quick one runs too, and neither selects
  the chip, as in Flutter 3.50.4, whose field waits for no second tap
  (`widgets/text_selection.dart:3738`). A double tap on a chip that takes no press selects it as a
  word. Where the platform draws the selection, the same answer keeps UIKit's gestures off the
  button (`press_target`, `text/text_store.rs`).
- **A field that takes no edits.** In a disabled field a chip takes no pointer, no focus and no
  action of a screen reader, as nothing of the field does, and it loses a focus it held. In a
  read-only field a chip keeps its gestures, and its handle refuses to take it out:
  `PlaceholderHandle::takes_edits` reads from the field that built the chip whether it is mounted,
  enabled and not read-only, and `remove` answers false while it is not. A field whose answer
  changed builds its children again, and a handle of the other answer is not equal to the one
  before, so a chip that compares its handle is built again too and can leave its button out. An
  application that takes a chip out of a read-only field itself asks the controller.
- `on_changed` hears nothing of a chip a handle takes out, as it hears nothing of any other edit an
  application makes through the controller (§10); the controller's listeners hear it.
- **Copy** writes `selected_text()`, which holds no placeholder's character (§10). A selection
  that holds only placeholders has no text to write, and a copy of it is not performed, as a
  copy of an empty selection is not on `main` (`clipboard.rs:114`).
- **Cut** removes the selection, its placeholders included, once the clipboard took the
  selection's text (`clipboard.rs:122`): the clipboard holds text, and a chip has no text form
  here. A selection that holds only placeholders has no text for the clipboard to take, so a
  cut of it deletes the selection at once, writes nothing to the clipboard and is performed.
  The cut that waits for the clipboard deletes only where the value and the selection are
  still the ones it wrote (§10's table), so a chip that took another's place while the write
  was under way is not deleted for it.
- **The primary selection** is claimed only for a selection that holds text. `claim_primary`
  claims for any selection today (`clipboard.rs:256`, `:264`) and would, for one that holds
  only placeholders, take the primary selection from another application and then answer
  nothing.
- Paste and a primary-selection paste are a `replace` with the clipboard's text.
- A controller that turns typed text into chips and what a chip writes to the clipboard are
  catalog work on top of this value. A chip's text form, when a clipboard format carries one,
  is a method the content trait gains.

### §12 Failure paths

- **Another number of children than measured placeholders.** `TextLayoutError::PlaceholderCount`
  from the measurement (§4). The object's layout fails, no child is shown until a layout
  succeeds (§5), and a field of many lines has no layout to read until one is whole
  (ADR-0492 §4).
- **A child whose layout failed** hands the object a stand-in size. The pass commits nothing
  of what it showed (§5), and the object lays out again in the frame the child recovers in.
- **A box that is negative, not finite or outside `f32`** is
  `TextLayoutError::InvalidPlaceholderSize` before the shaper sees it. A child that takes all
  the width it is offered answers such a size only where the object's own maximum width is
  unbounded (§5, step 1), as it would under any parent that hands it an unbounded width; the
  object's layout fails as above, and in a field the text is not shown until the child is
  bounded.
- **A placed box that is not finite** is `TextLayoutError::NonFiniteGeometry` from the check
  of placed geometry (§3). No rectangle that is not finite is published.
- **Parley's panics** on a box off a U+FFFC or two on one are behind `validate_request` (§4).
- **The paragraph's paint panics.** Its children are left out of the frame and of the
  semantics tree, and its regions, the ones among the children included, are still read
  (§6, ADR-0478 §4).
- **The mint is exhausted.** `insert_placeholder` returns the error, the value is as it was,
  and the content it was given is dropped when the call returns.
- **A content's `build` panics.** It is a build of the field's subtree and is contained as
  one. The value is not borrowed and is unchanged.
- **A content's `build` edits the controller.** The edit is an application edit after the
  snapshot: listeners hear it and the field builds again from the new value.
- **A content's `Drop` runs application code.** A content is dropped where its last holder
  lets go: the controller's value at `set_text` and `set_value`, a step that leaves the
  history (§10), the value a session of the store opened with (§10). Each of those holders is
  replaced under a borrow of the controller or of the store. The field's view is none of them: it
  keeps the text alone (§10), since what an element's view holds is dropped inside the element's
  update. A
  write keeps the contents whose last holder it let go (`Orphans`, `text/editing_text.rs`) and
  drops them once the borrow has ended and the new state is in place: the controller's through
  the `Outbox` of ADR-0287 (`Outbox::release`,
  `crates/flui-foundation/src/panic/commit.rs:63`), before its listeners are notified, and a
  session's with what it owes its owner (`OwnerCalls`), after `on_changed` and the listeners
  heard of it. A `Drop` that panics is contained there, the first failure is
  resumed after the rest ran, and the value is the new one. A `Drop` that edits the
  controller is an application edit after the write. A panic of a destructor while the
  thread already unwinds aborts, as in std (ADR-0281).
- **A session that ends after an application edit** is dropped whole by its generation, with
  the placeholders it would have removed still in the value.
- **A write whose stretch changes its number of U+FFFC** removes the stretch's placeholders
  (§9). The text is what was written, `on_changed` reports the change and each removed chip's
  child unmounts. Where the write is a step of the history (a key, a paste, a cut, an input
  session, a value set by assistive technology), the field's undo puts the chips back under
  their ids. Where it is the application's `set_text` or `set_value`, which begin a new
  history (§10), the loss cannot be undone.
- **A whole value written without a caret inside a run of chips** removes every chip either
  reading of the write covers (§9, step 2), and leaves the characters the text brought. A
  screen reader's set is undone by one undo; an application's `set_text` is not.
- **A placeholder removed while its child holds focus or a pointer.** The child unmounts with
  its key on the build that follows the edit, as any removed child does.

### State and its owners

| State | Its one owner | Every copy on `main` | What each copy becomes |
|---|---|---|---|
| The span tree | The widget that authored it (`RichText.text`, `rich_text.rs:45`; `Text`'s content, `text.rs:79`), which hands the paragraph's painter the same `Arc` (`TextPainter.text`, `crates/flui-painting/src/text_painter.rs:92`) | The flattened text and merged styles of one measurement (`ResolvedText.spans`, `measure.rs:348`); the shaped text and span records (`Shaping`, `shape_cache.rs:148`); the kept text's key (`TextKey`, `:415`); the paragraph's link and cursor runs and its plain text (`paragraph.rs:79`); the editable's plain text (`editable.rs:613`); the text a selection area shares with a paragraph (`selection_area/mod.rs:1211`) | Each stays written by the one path that writes it today, `set_text` or the measurement walk, and that walk visits a placeholder as the span of its one character. None is written by a second path |
| The placeholder list | The span tree: the list is derived by a walk of the tree (`InlineSpan::placeholders`) for each measurement. In a field, the value (below), whose offsets the editable is handed with its text | None: a placeholder is the root or absent, and its size is a field of the span | `ParagraphSpec.inline_boxes`, the two hashes a kept layout is found by (§3), and Parley's own list in the layout, each made from the walk's result in one measurement; the offsets and ordinals a selection area keeps beside each text (§6), read from the same span in the call that reads the text; in a long text, the offsets `set_text` takes with the text, in the one call |
| The child list | The element of `Text`, of `RichText` or of the field's view, which reconciles the children | None: both objects are leaves | `InlineContent`'s children, built with the span (§8) or from the value (§11); the render children, in ordinal order |
| A child's box | The child's layout | None | One `PlaceholderDimensions`, read from the child in each layout and passed to the measurement. The committed set is Parley's own list in the layout (§4), compared at the next layout; neither the painter nor the render object keeps a second one. The painter's copy for questions holds the boxes of the last question, in its own layout |
| Where the layout put the children | The committed layout, read from the pieces of its shown lines | None | The rectangles, built at the first read and dropped where the layout's lines move (§4); a child's parent data, written by the pass that reads them |
| What a layout showed of the children | The layout pass: the dropped `Laid` of ADR-0521 §3, or `InlineParts`, written by `perform_layout` alone (§5) | None | Paint, hit testing and the semantics visit read that one answer |
| The regions among the children | The paragraph's layout: `semantics_regions` derives them in each semantics pass (`paragraph.rs:1183`) | The two lists the walk reads (`semantics.rs:958`, `:1084`) | A third list read by the same walk in the same pass (§6); nothing keeps it between passes |
| Which text an inline child's texts stand in, and at which ordinal | The `Text` that mounts the child: the scope it wraps the child in (§6) | None: a nested text is a text of the area's own | The `InlineHost` each nested entry keeps, read from the scope in `follow` and read again when the scope notifies, in the build that moves an ordinal |
| The order of an area's texts and of two positions in them | Derived at each read by `reading_order` (`selection_area/mod.rs:986`) | The rule `(rank, byte)`, written twice (`mod.rs:860`, `input.rs:474`) | One function, which `covered` and `compare` call (§6) |
| What of a nested text is shown, and where | The render objects around it: every paragraph up to the area's content answers for its child (`InlineParts::shows`) and for its clip | The test for a host that is a text of the area, beside a walk that asked for excluded subtrees alone | One module of the selection area (`shown.rs`) derives both at each read, over `PipelineOwner::presents_to_semantics` and the clips of the paragraphs around the text; the order, the copy, the pointer and the keys read it (§6) |
| The part of a text a selection covers | The area's selection: two ends | The bytes each entry kept for its paragraph to highlight, written when the selection changed | `CoveredPart` (`covered_part.rs`) in each entry: what bounds the part, and the bytes derived from that, the text and the nested texts' places each time one of them changes (§6) |
| The editing value | `ControllerInner` | The shared handle's other holders: `SessionWrite.text` (`controller.rs:199`), the history's text and its steps' stretches (`edit_history.rs:36`, `:23`), `Doc.text` of the `original` a session opened with (`text_store.rs:596`), the change owed to `on_changed` (`:791`); the text the field's view hands the render object (`field_view.rs:32`); the `String` `text()` returns (`controller.rs:467`) and the one `selected_text()` returns (`:542`); the semantics value (`field_view.rs:234`); the masked text (`obscuring.rs:55`); the editable's plain text (`editable.rs:613`); the composition's origin (`controller.rs:242`, `text_store.rs:118`, `composition_ledger.rs:76`); a session's working copy (`text_store.rs:599`), the last reported document (`:226`) and a publication's snapshot (`:123`); the platform's own document, which on the web is an element's value the host mirrors (`text/web.rs:363`) | The handle's holders hold the value, the text and each placeholder's id and content, shared and copied on a write (§10); a step's stretches hold their placeholders, ids and contents. `text()`, the semantics value, the masked text and the editable's plain text are text for display, derived in each build from the snapshot of §11, with one U+FFFC for each placeholder; `selected_text()` leaves those characters out. The origins stay text and are never read for identity. The working copy, the last reported document, the publication's snapshot and the text of the field's view are text alone. The platform's document holds the characters, U+FFFC included, and no write changes what it sent (§9) |
| The input session's mirror | `EditableTextStore.reported` (`text_store.rs:226`) | The working copy and the snapshot above | The working copy is compared with the value the lock opened with, ids included, to decide a write-back (`:604`). The mirror and the snapshot hold the text alone (`PlatformText`), which is what the comparison that tells the platform (`:511`) reads (§10) |
| What a session wrote, by place | The session of one lock: `Replaced`, written by `Doc::replace` alone (§10) | None: each write is applied to the text and forgotten | Read once, when the lock is released, to make the replaces of the original value; dropped with the session, also one whose generation is stale |
| A placeholder's id and its content | The value the pair was minted into: `insert_placeholder` makes the pair, and no method changes either half | None on `main`. What this record keeps out is a table of the application's keyed by the id (option 18) | The key of the field's child (§11), derived in each build; the pair again in each holder of the handle and in each step of the history that removed or inserted the chip, which share the one content behind its `Rc` (§9, §10); a value cloned or set into another controller, which holds the same pair. The content is dropped with its last holder (§12) |

### What acceptance writes, and what each change rewrites

This record follows the protocol of the spec it belongs to
(`docs/plans/specs/render-object-coverage/tasks.md`, "Execution rules"): the change that
accepted it wrote the `Supersedes:` and `Superseded-by:` pairs, left the text of each
superseded section as it is, and added one bullet per unbuilt section to
[`docs/gaps.md`](../gaps.md#accepted-adr-sections-not-built-yet). The change that builds a
section removes its bullet and rewrites the records it makes untrue. The text of ADR-0223, of
ADR-0416 §6, of ADR-0491 §1 and of ADR-0492 so stays as it is; what was rewritten on
acceptance is the approved spec, and each change that builds rewrites the records of the last
table below.

**The pairs written on acceptance:**

| Superseded | By | For |
|---|---|---|
| [ADR-0223](ADR-0223-authored-semantics-regions.md), "`RenderBox` and `RenderSliver` expose before-child and after-child contributions" (`:39`) and "Identity is `(generational host RenderId, before/after namespace, logical key)`" (`:52`) | §6 | a third list among the children and a third namespace. Its identity authority, its key rules and its action routing stand |
| [ADR-0416](ADR-0416-text-shapes-per-ui-runtime-over-parley-and-crosses-the-display-list-as-neutral-runs.md) §6, "Grapheme and word boundaries for hit-testing, word selection and the editor come from ICU4X's segmenters" (`:275`) | §9 | those segmenters with one tailoring: a U+FFFC is a segment of its own. The rest of §6, its one Unicode source and its test stand |
| [ADR-0491](ADR-0491-the-lines-of-a-paragraph-at-a-width-are-added-up-from-its-shaping-and-placed-when-something-reads-them.md) §1, the list of texts for which no table is made (`:91` to `:100`) | §3 | a text that holds an inline box joins the list, under its last entry: its lines are not all as tall |
| [ADR-0492](ADR-0492-a-long-text-is-laid-out-in-blocks-and-an-edit-lays-out-the-blocks-it-touches.md), the consequence that `TextPainter` keeps placeholders as something "a field does not need" (`:169`) | §4 | `LongTextPainter` takes the boxes of its text, block by block. One text of one style, the blocks and their bounds stand |

ADR-0416 §1 stands: a paragraph is still one Parley layout, which now holds boxes. ADR-0503
and ADR-0533 stand: a box is a unit of a cut by the rule a cluster is, and a text with a box
is no label by the test a label has. ADR-0478 §4 stands: the regions among the children are
the node's own. ADR-0521 stands, and §5 says what each of its forms holds. ADR-0090's
`TextStoreEdit` keeps its methods and errors, and a lock is still written back once
(ADR-0142). ADR-0214, ADR-0282 and ADR-0487 stand: a placeholder's character is a run under
their rules, and a text nested in a text is one more text of its document, selected by two
ends as any other. ADR-0183 stands: a placeholder's span is sized as any span. ADR-0412
stands: §8 says what a text with children compares, and §9 what a field compares of a
content. ADR-0287 and ADR-0323 are followed as they stand (§9, §12).

**The bullets added to `docs/gaps.md` on acceptance,** each removed by the change named:

| Bullet | Removed by |
|---|---|
| ADR-0452 §1 to §4 and the boundary rule of §9: the span types, the ordinal, the inline box in the shaper and in both painters, the tailoring | the painting change |
| ADR-0452 §5 to §8 for a paragraph: inline children of `RenderParagraph`, `SemanticsRegions::among_children`, a text nested in a paragraph under a `SelectionArea`, `InlineContent` | the paragraph change |
| ADR-0452 §5 for the editable, the field's part of §6, and §9 to §11: `EditingText` and the content of a placeholder, its holders, the history's placeholders, one replace for the writes of a lock that touch, the field built from the value | the field change |

**The spec lines edited on acceptance,** under
`docs/plans/specs/render-object-coverage/`, since this record decides what they left
*proposed* or reverses them:

| Spec record | What it states | Rewritten to |
|---|---|---|
| `requirements.md`, R14's third bullet (`:990` to `:993`) | a U+FFFC in pasted, composed or programmatically replaced text is removed from the incoming text | it stays in the text. It is a character, unless the stretch a write changes holds as many U+FFFC as before, where each stays what it was (§9). "A placeholder enters the value only through the method that inserts one" stands: `insert_placeholder`, which takes the content the placeholder stands for |
| R14's second bullet (`:986` to `:989`) | a placeholder inside a replaced range is gone | it stays where the write hands its character back, and is gone otherwise (§9) |
| R14's acceptance (`:1011`) | `pasting_an_object_replacement_character_adds_no_placeholder` over paste, `set_text` and an IME commit | the test keeps its name, which is still true, and its table expects the character in the text; `a_write_that_hands_a_chips_character_back_keeps_the_chip`, `a_whole_value_write_removes_only_the_chips_it_leaves_out`, `an_id_only_change_reaches_on_changed_and_not_the_platform` and `undoing_a_deleted_chip_restores_its_id` join the list |
| R13's acceptance (`:949`) and its #35869 row (`:969`) | `harness_paragraph_places_a_child_after_a_truncated_one`, a paragraph whose first placeholder has no box and whose second has one | the row stands, and its paragraph is one a start ellipsis cuts: ADR-0503 hides a range at the start of a line, so a hidden placeholder stands before a kept one. `harness_paragraph_places_a_child_after_a_fixed_placeholder` joins it |
| `design.md`, decision 18 (`:880` to `:887`) and the ADR's row (`:746`) | one id per U+FFFC; the alternative fails because a session write carries the whole value | one id per placeholder position and §9's rule; the alternative's reason is corrected, since a session's edits are range replacements (`text_store.rs:193`), and it fails for the reasons option 6 gives below |
| `design.md`, "Unverified" (`:971`) and `design-parity.md` W14 (`:1089`, `:1091`) | Parley 0.13.0; `parley_text/shape.rs` drops the placed box | 0.14.0 (`Cargo.toml:584`); the three readers that pass a box over (`kept_line.rs:105`, `line_ends.rs:631`, `shape.rs:1257`) |
| W14, the span tree (`:1105`) and `tasks.md`, the painting task (`:296`) | `PlaceholderSpan` keeps its `serde` form | it keeps the derive; its form and that of a `TextSpan` with children change (§1) |
| W14, the count (`:1112`) | the paragraph refuses a count that differs | the painter checks it once for both objects (§4) |
| W14, `InlineBoxes` (`:1127`, `:1160`) and `tasks.md`, the paragraph and field tasks (`:319`, `:323`, `:333`) | `InlineBoxes` in `text/inline_boxes.rs`, committing to a `SliverParts` | §5: the dropped `Laid` of ADR-0521, or `shown::InlineParts` while the text family has the form of `main`; a `SliverParts` begins from sliver constraints |
| W14, layout (`:1133` to `:1136`) and intrinsics (`:1140`) | `Arity` becomes `Variable`; two passes inside one `perform_layout`; children measured by `compute_dry_layout` | §5: one sequence, which is one body under ADR-0521 |
| W14, semantics (`:1146`) | children take their place by ADR-0226's reading order | by `SemanticsRegions::among_children` (§6): a parent cannot key a child |
| W14, widgets (`:1158`) | `RichText` mounts a multi-child element | `Text` mounts the children too, through the `children` hook of a render view with state (§8) |
| W14, the value (`:1170` to `:1174`), `tasks.md`, the record's task (`:281`) and the field task (`:335`) | one `PlaceholderId` per U+FFFC in order; ids from the controller's own `IdMint`; `replace` removes U+FFFC from the incoming text | the position list, the module's process mint, §9's three steps, and `insert_placeholder(at, content)`, which records the content the placeholder stands for beside its id |
| W14, who builds the spans (`:1185` to `:1187`) and `tasks.md`, the field task (`:338` to `:339`, `:345`) | the field asks an inline-child builder for the child of each `PlaceholderId` | the child is built by the placeholder's content, which the value holds (§9, §11): the field takes no builder |
| W14, the holders (`:1176` to `:1184`) | the controller's text and the session's document are `String`s; `insert_str`, `insert_str_at`, `set_text` and `backspace` become calls of `replace` | the holders share one handle (§10), and the writes of `main` are range replaces already |
| W14, the history (`:1191`) | "The undo history keeps text alone today; it restores values then" | it restores values: a step holds the placeholders of its stretches, with their ids and contents (§10) |
| W14, the rejected alternative (`:1202`) | a session write is the whole value | corrected as in decision 18 |
| `tasks.md`, the painting task's tests (`:305`) | `a_truncated_placeholder_has_no_box_and_a_later_one_keeps_its_own` | `a_hidden_placeholder_has_no_rect_and_the_others_keep_theirs` and `a_measured_placeholder_after_a_fixed_one_is_found_at_its_own_ordinal` |

**The records each change makes untrue and rewrites.** They state what `main` does today:

| Record | What it states | Rewritten by |
|---|---|---|
| `crates/flui-painting/src/typography/README.md:14` | lists `PlaceholderDimensions` with no account of what it carries | the painting change |
| `crates/flui-painting/src/text_painter/measure.rs:361` and `:431` | "the caller tracks placeholder positions separately"; the shaper gives the character a glyph | the painting change |
| `crates/flui-painting/ARCHITECTURE.md`, "Text" (`:202`) | a measurement combines the shaping scratch and the sizing | the painting change, which adds the boxes |
| `crates/flui-painting/src/text_boundaries.rs:1` and `crates/flui-painting/ARCHITECTURE.md:27` | grapheme and word boundaries, those of ICU4X's segmenters, which Parley clusters with | the painting change, which adds the tailoring, the shaping split that keeps the shaper in step and the line break beside a box (§3) |
| `crates/flui-painting/src/text_painter/measurement.rs:53` | "only the box can have changed here" | the painting change: the box and the boxes' sizes |
| `crates/flui-painting/src/parley_text/line_ends.rs:623` | a line is as tall as the boxes of the spans on it | the painting change: and as an inline box on it |
| `crates/flui-painting/src/text_painter/long_text.rs:51` | a text with placeholders is a `TextPainter`'s | the painting change |
| `crates/flui-semantics/src/regions.rs:51` | regions are contributions around the children, in two lists | the paragraph change |
| `crates/flui-objects/src/shown.rs:1` and `crates/flui-objects/ARCHITECTURE.md`, "An overflow clip is one answer, written when layout commits" (`:608`) | three shown records | the paragraph change, where it adds `InlineParts` (§5) |
| `crates/flui-objects/src/text/paragraph.rs:19` and `:1208` | inline children are out of scope; the label covers "the plain-text case" | the paragraph change |
| `crates/flui-objects/ARCHITECTURE.md`, "Spoken span labels preserve rendered text and child content" (`:132`) | the label retains a span's children; nothing on a placeholder | the paragraph change, with a "Mapping decisions" entry for what §5 shows |
| `crates/flui-widgets/src/text/rich_text.rs:1` | `RichText` lays out a tree of spans | the paragraph change |
| `crates/flui-widgets/src/text/selection_area/mod.rs:1`, `:71` and `:122`, and `crates/flui-semantics/src/tree.rs:775` | each text beneath an area is a text of its own, the texts a selection spans are joined by a line break and every text between the two ends is selected whole; a document's texts are not looked for below a text | the paragraph change: a text nested in a paragraph (§6) |
| `crates/flui-view/src/view/stateful_render.rs:129` | a render view with state builds the render object's child | the paragraph change: or its children |
| [ADR-0322](ADR-0322-a-control-mounts-one-element-for-its-behaviours.md) §4 | the state builds one child or none, and a user that needs several brings the change with it; its listing of `RenderViewState` has `child` alone | the paragraph change: `children`, whose default is the one of `child` (§8) |
| `docs/agents/views.md`, "Current forms" | no row for a widget inside text | the paragraph change adds one: `InlineContentBuilder::widget`, not a measured placeholder paired with children by hand; the field change adds `insert_placeholder` with the content the chip stands for and `segments`, not a scan of a value for U+FFFC or a table of the application's keyed by `PlaceholderId` |
| `crates/flui-objects/ARCHITECTURE.md`, the links of a paragraph (`:177` to `:180`) | a link whose children all set their own covers no text and is no link (`TextSpan::link_covers_text`); a textless span's label is bounded by the paragraph | the painting change renames the test (§1), and the paragraph change adds the link that holds only a placeholder, whose region is its box (§8) |
| `crates/flui-objects/src/text/editable.rs:1` | the editable is text with no children | the field change |
| `crates/flui-widgets/src/text/controller.rs:1`, `:136` and `:539` | the controller owns a text buffer; `selected_text` is the selected text | the field change |
| `crates/flui-widgets/src/text/shared_text.rs:10` and `crates/flui-widgets/src/text/text_store.rs:108` | the handle shares a text; the document is the controller's fields in UTF-8 bytes | the field change, in which `editing_text.rs` replaces the first |
| `crates/flui-widgets/src/text/editable_text/clipboard.rs:102` and `:254` | a cut deletes what the clipboard took; a claim follows the selection | the field change: a selection of placeholders alone (§11) |

### What each change builds

- **The painting change** builds §1 to §4 in `flui-painting`, with every user of the forms §1
  lists, and the boundary rule of §9 in `text_boundaries` with the shaping split of §3. It
  carries this record as its pipeline decision, and says in its body that it builds accepted
  sections of it.
- **The paragraph change** builds §5 to §8 for `RenderParagraph`, `Text` and `RichText`: the
  children and what the layout shows of them in the form the text family then has,
  `SemanticsRegions::among_children` in `flui-semantics` with its walk in `flui-rendering`,
  the `children` hook in `flui-view`, the selection area's order, copy and hit for a text nested
  in a paragraph with the texts `flui-semantics` lists beneath a document (§6), and the gallery
  story.
- **The field change** builds §5 for `RenderEditable`, §9 to §11, the field's part of §6 and
  the store's one replace for the writes of a lock that touch (§10), with the gallery story
  and the `coverage.toml` rows. It owes runs on each host as rows of
  `crates/flui-native/platform-parity.toml`: composing and deleting beside a placeholder; a
  reconversion over a selection that holds one, committed unchanged, committed as another
  candidate and cancelled; an undo after a deleted chip, by the chord and by the platform's
  edit menu, on the web above all; and what the host's screen reader reads at a chip in a
  field and in a paragraph, and what it writes when it sets the value.

Each change carries its `changelog.d` fragment (§8).

### Consequences

- Good, because the boxes, the children and the rectangles have one entry per measured
  placeholder and one count check, so no reader meets lists of different lengths: Flutter's
  #35869 and #69787 have no place to happen.
- Good, because a field's spans are built from its value, so the two texts of #107432 are one.
- Good, because a child's size change breaks lines again and shapes nothing, in a paragraph
  an ellipsis cuts too, and in a long field lays out one block.
- Good, because the shaper, not a second pass of FLUI's, places a box under bidirectional
  reordering and justification.
- Good, because text inside a chip is selected, highlighted and copied in its sentence, by the
  ordinal its span tree states and not by where it happens to be drawn.
- Good, because a mark beside a chip stays on the chip's line by the rule that keeps it beside
  a word, from the segmenter every other boundary comes from.
- Good, because a paragraph reads by regions by what its spans hold and not by what a layout
  shows, so a change of width keeps its nodes.
- Good, because a store never changes text an input method wrote, and a chip stays through a
  write that hands its character back, by the same rule for a host, an application and
  assistive technology.
- Good, because what an input session writes at one place under one lock is read as one edit,
  at the seam: a Wayland `done` and two `SetText` calls keep a chip they write back, and no
  host folds its own writes.
- Good, because `text()`, edited and written back with `set_text`, removes only the chips
  whose characters the edit removed.
- Good, because an undo puts a chip back under its id, also after a screen reader set the
  value: that set is one step of the history, where on `main` it ends the history.
- Good, because a chip's data is in the value: an application keeps no table by id, deletes
  nothing when a chip leaves and misses nothing when an undo brings it back, and a listener
  reads the new chip inside the edit that inserted it.
- Good, because a field that is handed a value shows its chips with no builder passed through
  the catalog's fields.
- Bad, because `TextSpan.children` and `PlaceholderSpan`'s fields change, and every constructor
  of either in the workspace moves in one change.
- Bad, because a paragraph that holds a box has neither a label nor a table of line ends, so
  Parley breaks its lines at each width that moves them.
- Bad, because the line break beside a box is answered with one code point of context: an
  opening bracket, two spaces and a chip may break before the chip.
- Bad, because an intrinsic width of a paragraph with children copies the shaping the first
  time it is asked with other boxes than the layout's, where a paragraph of text reads both
  widths from its layout.
- Bad, because a selection area's order of texts is a tree where it was a list: `covered`,
  `joined`, `position_at` and the key steps each learn the nested case, and a `Text` under an
  area mounts one scope for each inline child.
- Bad, because a child inserted into a paragraph that reads by regions renumbers the text
  stretches after it, so their nodes are new ones, as after an inserted link.
- Bad, because a link that holds only a widget is named by a label its author has to give: one
  without it is published with no name.
- Bad, because a U+FFFC pasted into a field shows as its font draws it. Removing it is a
  formatter's work, and the controller has none (`controller.rs:291`).
- Bad, because the application's `set_text` and `set_value` begin a new history, so a chip one
  of them removes is not brought back by the field's undo.
- Bad, because a stretch that changes its number of U+FFFC loses every chip in it, also one
  whose character it wrote back, and a whole value written without a caret inside a run of
  chips loses every chip of the run that either reading covers.
- Bad, because a stretch that holds as many U+FFFC as before keeps its chips also when the
  writer did not copy their characters: a paste of text with one U+FFFC over a selection that
  holds one chip leaves the chip.
- Bad, because a chip that is cut and pasted, or removed under one lock of an input method and
  written back under a later one, returns as a character; the field's undo is what brings it
  back. A clipboard format of the field's own or an origin that carries ids would bring it
  back without one.
- Bad, because the web host's element has an undo history of its own, which puts back a
  character and not a chip.
- Bad, because a content is behind `Rc<dyn PlaceholderContent>`: one allocation for each chip,
  a call through a table to build it, and a read back to its own type that answers `None` for
  another, which the compiler cannot rule out.
- Bad, because the history keeps the contents of the chips its steps removed, up to 1000
  steps, and what a content owns on the heap is outside the history's bound of bytes.
- Bad, because a content's `Drop` is application code that every holder of the handle has to
  let run outside its borrow (§12).
- Bad, because the value has no serialized form: a draft with chips is written by the
  application from `segments()`.
- Bad, because the mint of `PlaceholderId` is a process counter, so a test must not assert an
  id's number.
- Bad, because `Middle` is not where Flutter puts it: a catalog that copies a Flutter layout
  with a middle-aligned span is off by the difference between half an x-height and half the
  ascent less the descent.
- Neutral, because `PlaceholderSize::Fixed` keeps a box with no child, which a paragraph
  reserves and nothing fills.
- Neutral, because the record `InlineParts` lives only as long as the text family has the
  form of `main`.

### Confirmation

- **The compiler.** `EditingText` has no public field, so no other crate writes its text or
  its list outside `replace` and `insert_placeholder`, and inside `flui-widgets` the history's
  restore is the one writer beside them. `PlaceholderId` has no public constructor, and
  `insert_placeholder` has no form without a content, so a placeholder with nothing to show
  cannot be made. `EditingPlaceholder::content` names its type, so a content read as another
  type is `None` and not a cast. `TextSpan.children` is
  `Vec<InlineSpan>`, so a walker that reads only text spans does not compile. `TextKey::of`
  names every field of `ParagraphSpec`, so the crate does not build until the
  boxes are found by, as each other field is. `PlaceholderSize` and `InlineSpan` are matched with no
  wildcard. `InlineContent` has
  no constructor that takes a child list.
- **§1 to §4**, in `crates/flui-painting/tests/`: `a_placeholder_takes_one_text_position`,
  `a_nested_placeholder_reserves_its_box_on_the_line`,
  `a_nested_placeholder_is_aligned_against_the_span_that_holds_it` (a box in a span of another
  font size than the paragraph's),
  `an_object_replacement_character_in_a_spans_text_is_shaped_as_text`,
  `a_span_tree_rebuilt_with_the_same_shape_names_the_same_ordinals`,
  `a_measured_placeholder_after_a_fixed_one_is_found_at_its_own_ordinal`,
  `a_hidden_placeholder_has_no_rect_and_the_others_keep_theirs` (under `max_lines`, and under
  an ellipsis at the end, at the start and in the middle: the start row has a `None` before a
  rectangle, and the kept box stands after the ellipsis),
  `a_line_is_as_tall_as_the_boxes_it_shows` (a tall box the ellipsis hides),
  `every_placeholder_alignment_places_its_box_against_its_span` (one row for each of the six),
  `a_baseline_placeholder_sits_on_the_baseline`,
  `placeholders_in_right_to_left_text_are_ordered_with_their_runs`,
  `a_justified_line_moves_its_placeholders`,
  `a_box_keeps_the_punctuation_beside_it_on_its_line` (a comma, a full stop and a closing
  bracket after a box and an opening bracket before one, each at a width that holds the box
  with its mark and not the word after; a space after a box and a letter before one, where
  the line breaks; a fixed box and a measured one),
  `a_box_in_a_text_with_a_synthesized_weight_is_placed_once` (the box and a shaping split are
  in the layout the second build leaves),
  `a_text_with_a_box_is_no_label_and_has_no_table_of_line_ends`,
  `a_painter_without_a_placeholders_dimensions_returns_an_error` (too few and too many, each
  naming both numbers), `a_placeholder_size_that_is_not_finite_is_refused`,
  `a_changed_placeholder_size_breaks_lines_again_without_shaping` (the three rows of its
  target), `a_changed_placeholder_size_lays_out_its_block_alone`,
  `a_long_text_places_a_box_in_the_block_that_holds_it` (a box in the first, a middle and the
  last block, and an edit that moves it to another),
  `a_layout_asked_again_with_other_boxes_is_laid_out_again` (the same box, fonts and sizing),
  `a_placeholder_that_became_a_character_is_shaped_again`,
  `an_intrinsic_width_asked_with_other_boxes_shapes_nothing`,
  `an_intrinsic_width_asked_first_shapes_once`,
  `an_intrinsic_width_reads_the_boxes_it_is_asked_with` (other boxes than the committed
  layout's, and the committed layout unchanged after it),
  `a_shared_shaping_is_copied_before_a_box_is_edited` (two paragraphs of one text and other
  box sizes, each with its own rectangles) and `text_without_placeholders_shapes_as_before`,
  whose existing snapshots do not change.
- **§9's boundary rule**, in `crates/flui-painting/tests/text_boundaries.rs`:
  `an_object_replacement_character_is_a_grapheme_and_a_word_of_its_own`, with a combining mark
  and a joiner after the character and a prepended mark before it; and
  `the_editor_steps_the_graphemes_the_painter_snaps_to` (ADR-0416 §6's test, in
  `crates/flui-widgets/tests/editable_text.rs`) gains a row for a box and one for a U+FFFC
  with no box, each followed by a combining mark. The second row is what holds the shaping
  split's boundary, which Parley documents as its behaviour "currently".
  `a_line_breaks_beside_an_object_replacement_character_as_uax_14_says`, in the same file, is
  §3's rule as pairs: none before each of the marks §3 names, none after an opening bracket,
  with one space between too, and one beside a letter, a digit, a hyphen and another U+FFFC.
- **§5**, as harness rows in `crates/flui-objects/tests/`:
  `hits_and_publishes_a_child_only_where_it_paints` for `RenderParagraph` and for
  `RenderEditable`, which `every_keeper_of_a_shown_record_runs_the_shared_row` requires where
  `InlineParts` is in `RECORD_TYPES`;
  `harness_paragraph_places_an_inline_child_on_its_line`,
  `harness_paragraph_aligns_an_inline_child_to_the_baseline`,
  `harness_paragraph_lays_each_inline_child_out_once`,
  `harness_paragraph_drops_a_truncated_inline_child_from_paint_hits_and_semantics`,
  `harness_paragraph_places_a_child_after_a_truncated_one` (a start ellipsis),
  `harness_paragraph_places_a_child_after_a_fixed_placeholder`,
  `harness_paragraph_orders_inline_children_right_to_left_in_rtl`,
  `harness_paragraph_places_inline_children_in_mixed_direction_text`,
  `harness_paragraph_moves_an_inline_child_with_justified_text`,
  `harness_paragraph_intrinsics_include_inline_children` (one line, and wrapped; a child whose
  minimum and maximum intrinsic widths differ),
  `harness_paragraph_dry_layout_includes_inline_children` (a baseline-aligned child, and a
  child whose dry layout is an error),
  `harness_paragraph_bounds_a_child_by_its_own_width_when_it_does_not_wrap`,
  `harness_paragraph_refuses_children_that_differ_from_its_placeholders`,
  `harness_paragraph_shows_no_child_after_a_failed_layout`,
  `harness_paragraph_without_inline_children_lays_out_as_before`; and for the editable
  `harness_editable_steps_the_caret_over_an_inline_child`,
  `harness_editable_caret_beside_an_inline_child_has_the_line_height`,
  `harness_editable_caret_reaches_the_end_after_a_trailing_inline_child`,
  `harness_editable_steps_over_two_leading_inline_children`,
  `harness_editable_selection_shows_over_an_inline_child_with_a_background`,
  `harness_editable_backspace_removes_an_inline_child_whole`,
  `harness_editable_offsets_agree_beside_a_multi_unit_character`,
  `harness_editable_moves_and_clips_an_inline_child_with_its_scroll` (paint, hit test and the
  semantics clip of a child scrolled out, along the line and down the lines, and that only the
  children in the field's box paint), `harness_editable_of_one_line_scrolls_through_a_position_it_shares`,
  `harness_editable_places_an_inline_child_in_a_field_of_many_lines`,
  `harness_editable_bounds_an_expanding_child_by_the_fields_width`,
  `harness_editable_measures_itself_with_its_inline_children`,
  `harness_editable_refuses_children_that_differ_from_its_placeholders` and
  `harness_editable_shows_no_child_whose_layout_failed`.
- **§6**, in `flui-rendering`'s tests: `regions_among_children_are_read_between_them` (a
  region before a child that is not visited; entries out of slot order; a slot past the last
  child; a host whose paint is poisoned and a host that excludes its subtree, each of which
  reads every entry in list order and no child) and
  `a_node_is_presented_by_what_stands_between_it_and_the_one_it_is_asked_within` and
  `a_node_that_presents_no_child_is_presented_itself` (against what the walk reads); in
  `flui-objects`' harness, `harness_paragraph_reads_a_link_by_its_words`,
  `harness_paragraph_reads_the_widget_of_a_link_whose_words_are_cut`,
  `harness_paragraph_reads_its_children_by_the_box_that_clips_them`,
  `harness_paragraph_reads_a_routed_link_that_says_nothing` and
  `harness_paragraph_reads_the_children_of_a_silenced_text`; in `flui-material`'s tests,
  `a_control_is_named_by_the_words_beside_a_widget_in_its_label`. As modules of
  `crates/flui-widgets/tests/main.rs`: `an_inline_widget_is_read_where_it_stands`,
  `an_inline_widget_without_semantics_leaves_the_others_nodes_in_place`,
  `a_first_inline_widget_keeps_the_identity_of_the_regions_before_it` (a paragraph with a link
  gains a child after it),
  `a_paragraph_keeps_its_regions_when_its_only_inline_widget_is_hidden` (the node of each
  region at a width whose ellipsis hides the chip is the node it has at the widths before
  and after),
  `a_selectable_paragraph_hosts_a_placeholders_run_in_a_region`,
  `a_selection_crosses_an_inline_widget_as_one_position`,
  `text_copied_across_an_inline_widget_leaves_it_out` (a placeholder left out, a U+FFFC of a
  span's own text copied),
  `a_text_in_a_chip_is_selected_inside_its_paragraph` (a chip that holds a `Text`, both ends
  in the paragraph on either side of it: the chip's text is covered, the chip is tinted once
  and the copy is the sentence with the name in its place and no line break; an end inside
  the chip's text, where that text paints its own part and the paragraph's stops at the
  placeholder),
  `a_text_in_a_chip_is_copied_in_its_place_across_two_paragraphs` (the selection runs from
  the first paragraph into the second: one line break, between the paragraphs; the same with
  semantics on and off),
  `a_pointer_over_a_chips_text_hits_that_text` (and over the chip's padding, the paragraph),
  `the_keys_step_through_a_text_in_a_chip` (by character and by word, in both directions;
  a chip with no text as one character),
  `a_chip_inserted_before_another_moves_its_texts_place` (the order follows the ordinal in
  the build that inserts it),
  `two_texts_in_one_chip_are_copied_with_a_space`,
  `the_keys_step_past_a_silenced_text_into_the_texts_in_its_chips`,
  `the_line_keys_take_an_end_under_a_silenced_text_from_the_line_around_it`,
  `an_end_in_a_text_that_is_silenced_goes_on_to_the_next_text_there`,
  `a_text_in_a_chip_of_a_rich_text_is_a_text_of_its_own`,
  `a_text_in_a_chip_an_ellipsis_hides_is_not_copied` (with semantics on and off),
  `a_text_in_a_chip_a_rich_text_hides_is_not_selected` (in the area and in a chip; found by no
  pointer; with semantics on and off),
  `an_end_in_a_chip_an_ellipsis_hides_stands_at_its_place` (with semantics on and off; a key
  moves it on, and it is where it was once the chip shows),
  `a_selection_inside_a_hidden_chip_holds_nothing`,
  `a_pointer_over_a_clipped_chip_hits_what_is_seen_there`,
  `a_selection_from_a_chip_follows_an_edit_of_the_text_around_it` (in the frame of the edit),
  `an_end_in_a_text_whose_chip_passes_it_selects_the_other_way`,
  `a_selection_from_a_chip_follows_a_chip_inserted_before_it`,
  `a_text_that_joins_a_selection_is_highlighted`,
  `an_empty_text_in_a_selection_is_highlighted_once_it_has_words` (between two texts, and beside the
  end in a chip),
  `a_selection_on_a_page_that_is_not_shown_stands_as_texts_join` (with semantics on and off),
  `a_chip_past_a_line_limit_is_tinted_once_when_there_is_room_for_it`,
  `the_handle_of_an_end_in_a_chip_an_ellipsis_hides_stands_at_its_place`,
  `a_toolbar_stands_over_the_shown_part_of_a_chip_the_paragraph_clips`,
  `a_chip_that_leaves_hands_its_end_to_the_text_around_it`,
  `select_all_takes_a_text_in_a_chip_in_its_place`,
  `the_line_keys_take_an_end_in_a_chip_from_its_place_in_the_line`,
  `a_text_two_chips_deep_is_selected_in_its_place`,
  `the_keys_step_between_two_texts_in_one_chip`,
  `a_text_in_a_fields_chip_joins_no_selection_area` (a field with a chip between two texts of
  an area: the copy holds the two texts, and a pointer over the chip selects nothing of it); in
  `flui-semantics`' tests,
  `a_document_lists_a_text_nested_in_a_text_after_it`; and
  `a_chip_in_a_field_is_a_node_under_the_fields_node`,
  `a_chip_is_a_node_of_its_own_in_a_merged_field` (a label and a field with a chip under one
  `MergeSemantics`: the merged node has no name of the chip and no click) and
  `a_value_set_by_assistive_technology_removes_only_the_chips_it_leaves_out` (the old value
  less a word keeps every id; one chip's character left out removes that chip; no U+FFFC
  removes all; each set is performed),
  `a_value_set_by_assistive_technology_is_one_step_of_the_history` (one undo after a set that
  removed a chip restores the text and the chip under its id, the steps made before the set
  are still undone after it, and a set to the same text records none) and
  `a_value_set_by_assistive_technology_ends_a_composition_first`.
- **§7 and §8**, in the same place:
  `a_widget_nested_in_a_styled_span_is_laid_out_in_the_text` (through `Text::rich` and through
  `RichText`), `text_inside_an_inline_widget_is_scaled_once`,
  `an_inline_widget_keeps_its_state_when_the_text_around_it_changes`,
  `a_text_with_inline_children_is_rebuilt_when_its_children_are_built_anew`,
  `a_text_without_inline_children_is_compared_as_before`,
  `a_measured_placeholder_appended_as_a_span_is_a_layout_error` (through `span`, through the
  span `nested` is handed and through `From`),
  `a_link_around_text_and_a_widget_routes_a_tap_the_widget_does_not_take` (built with
  `nested`: the tap on the text and the tap on the widget's box each reach the link, and a
  child that takes the tap keeps it),
  `a_link_that_holds_only_a_widget_is_a_link` (it is tapped and focused over the box, shows
  the pointer cursor, and its region carries the span's label),
  `an_inline_content_builder_chains_on_a_temporary_and_fills_in_a_loop`,
  `a_widget_whose_building_panics_leaves_the_builder_as_it_was`; in
  `crates/flui-painting/tests/`, `a_link_covers_a_placeholder_it_holds` (a link around a
  fixed placeholder, around a measured one, and around a child span that sets its own link,
  which it does not cover); and the gallery's
  `every_catalog_export_is_shown_or_classified` and `every_page_opens_at_its_route_and_settles`
  over the two stories.
- **§9 to §11**, in `flui-widgets`: beside the type,
  `an_editing_text_keeps_its_placeholders_through_every_replace` (a table of ranges before,
  after, across and beside a placeholder and of texts with as many, fewer and more U+FFFC than
  the range, checking the invariant and the text after each),
  `a_replace_reaches_only_the_stretch_it_changes` (a whole-range write that changes one word,
  one that leaves one chip's character out, one that changes nothing),
  `a_write_inside_a_run_of_chips_removes_what_the_text_cannot_place` (two and three adjacent
  chips less one U+FFFC over the whole range; a chip and the text up to the next chip
  removed; a placeholder between two characters, over the whole range; the same deletions
  over the one character's range, which remove one chip),
  `an_edit_of_a_value_without_placeholders_copies_only_a_shared_one`,
  `an_edit_of_a_value_with_placeholders_allocates_only_for_its_text`,
  `a_cloned_value_shares_its_ids_and_contents` (the clone, a snapshot set into a second
  controller, and an edit of one that leaves the other as it was) and
  `two_values_are_equal_by_text_and_ids_without_calling_a_content`; in `tests/`,
  `a_field_builds_one_inline_child_per_placeholder_in_its_value`,
  `a_placeholders_content_is_read_back_from_the_value` (as its own type; `None` as another;
  two content types in one value),
  `a_listener_reads_an_inserted_placeholders_content_inside_the_edit`,
  `a_content_is_dropped_when_nothing_can_show_its_chip` (alive while the value holds the
  chip, while a step can undo its removal and while a step can redo its insertion; dropped
  when a new edit cuts off the redo, when the step is the oldest of 1000 and leaves, and at
  `set_text`), `a_mounted_field_keeps_no_content_its_value_let_go` (a field never focused, one
  that lost the focus, a read-only one, one handed another controller),
  `a_chip_removes_itself_through_its_handle` (`remove` from the chip's own
  button, undone and redone; false once the value does not hold it and once the controller is
  gone), `a_chip_with_a_remove_button_does_not_keep_its_controller` (the field and the
  controller go while the test holds a handle: the content is dropped),
  `a_chip_set_into_another_field_removes_itself_from_that_field`,
  `a_chip_does_in_a_field_what_the_field_lets_it_do` (a pointer, the focus and a screen reader's
  press at a chip of a disabled, a read-only and an editable field; a handle made in the last one,
  asked in each and once the field is gone),
  `quick_presses_on_chips_buttons_are_all_the_buttons` (by mouse and touch, in a field of one line
  and of many: two presses 60 ms apart on one button and on the buttons of two chips, and a held
  one), `a_press_on_a_label_of_a_chip_is_the_fields` (the caret on either side, and a double tap),
  `a_button_of_a_chip_in_the_field_keeps_its_press` (a window whose platform draws the selection),
  `a_chip_the_focus_comes_to_scrolls_into_the_field` (Shift+Tab to a chip the field scrolled away,
  in a field of one line and of many, in a page that shows the field and in one that does not),
  `a_field_holds_no_content_its_value_let_go` (dropped inside the `set_text`, before a frame),
  `control_t_carries_a_placeholder_past_a_character_with_its_id` (between two chips, and between a chip and a letter),
  `pasting_an_object_replacement_character_adds_no_placeholder` (a paste, `set_text` and an
  input method's commit, one table: the character is text and the store holds what was sent),
  `a_write_that_hands_a_chips_character_back_keeps_the_chip` (the table of its target; the
  session rows start, update and end a composition over a selection that holds the chip),
  `a_whole_value_write_removes_only_the_chips_it_leaves_out` (`set_text`, a journal replay's
  whole replace and the semantics action),
  `a_write_that_changes_its_count_of_object_characters_removes_its_chips`,
  `an_id_only_change_reaches_on_changed_and_not_the_platform` (the store's observer hears no
  `text_changed`, and the next report diffs against the new document),
  `composing_beside_a_chip_keeps_the_chip` (a composition started, updated and committed
  through the input session), `deleting_the_first_of_two_chips_keeps_the_seconds_state` (the
  first comes back from an undo in a later frame with a new state),
  `undoing_a_deleted_chip_restores_its_id` (a backspace, a cut and a typed replacement, each
  undone and redone, the content with the id),
  `a_deleted_chip_is_a_step_of_its_own` (each undo brings back one of the chips deleted one
  after another),
  `a_set_text_begins_a_new_history_and_its_chips_do_not_return` (`set_text` and `set_value`
  over a value with chips: nothing is left to undo, and the chips are not in the value),
  `an_edit_through_any_controller_method_keeps_text_and_placeholders_in_step` (the controller's
  write methods, undo, redo and a session write, one table),
  `a_session_that_ends_after_an_inserted_placeholder_is_dropped`,
  `copying_across_a_chip_leaves_it_out` (the clipboard and the primary selection),
  `a_cut_removes_the_chips_of_its_selection` (text and chips; chips alone, which writes
  nothing; a chip swapped for another while the clipboard's answer is awaited, which deletes
  nothing), `a_selection_of_chips_alone_claims_no_primary_selection`,
  `a_placeholders_content_runs_with_the_controller_released` (a content whose `Drop` edits the
  controller, dropped by `set_value`, by a step that leaves
  the history and by a session's write-back; a `Drop` that panics, after which the value is
  the new one and the next edit works),
  `a_content_that_edits_the_controller_as_it_builds_shows_the_edit`,
  `a_content_whose_build_panics_leaves_the_value_and_the_next_build`,
  `a_chip_removed_while_the_field_is_in_use_leaves_the_field_at_work` (under a drag across it, under
  a press on its own button and under a composition beside it),
  `a_break_an_input_method_writes_beside_a_chip_leaves_the_chip` (in a field of one line, which
  drops the break, and of many) and
  `an_obscured_field_masks_a_placeholder_and_builds_no_child`. The scenario
  `perf_scaling_a_key_in_a_long_field_costs_what_it_does_in_a_short_one` keeps its baselines.
  Beside the store, `the_writes_of_one_lock_that_touch_are_one_replace` (the writes of a
  `done`: the preedit removed, a deletion around the cursor over a chip, the commit that brings
  its character back and a new preedit, after which the chip has its id; two replaces of one
  range, the second bringing the character back; a chip deleted in one place and a letter typed
  in another, which removes that chip alone; a backspace over the second of three adjacent
  chips, which removes that one; and the first two again under two locks, where the chip
  returns as a character), `a_lock_that_writes_nothing_leaves_the_chips` and
  `a_write_loses_its_breaks_and_keeps_its_placeholders` (200 lines written with `\r\n`, with chips
  among them and without, in a field of one line and of many).
- **Runs owed on devices** are the rows the field change adds to
  `crates/flui-native/platform-parity.toml`.

## Pros and cons of the options

### 1. Inline span children, a child at its ordinal, a Parley box edited in place, a value whose position list carries each content

- Good, because each list has one entry per placeholder, present or `None`.
- Good, because the ordinal is derived and has no lifetime, and the id lives where edits are.
- Good, because Parley 0.14.0 already places, reorders and justifies a box as a cluster, and
  the pipeline of `main` already moves a shaping to other rules without shaping it.
- Good, because no text is altered on its way into a value, so the store holds what the
  platform holds.
- Good, because a write that hands a chip's character back keeps the chip, whatever the text
  around it became and however much of the value the write covers, and `set_text(text())`
  changes nothing.
- Good, because a chip's data and its child are one value of the application's own type, held
  where the chip is held: there is no table to keep in step and no builder to pass.
- Bad, because the span types change for every caller.
- Bad, because a foreign U+FFFC in a field is visible.
- Bad, because equal counts are read as "the same characters in the same order": a paste that
  holds one U+FFFC over a selection that holds one chip keeps the chip (§9).
- Bad, because a write the text cannot place inside a run of chips removes the run's chips
  where a guess would have kept all but one.
- Bad, because the content is a trait object behind an `Rc`, read back by a cast that can
  answer `None`, and its `Drop` is application code the holders have to let run outside
  their borrows.

### 2. Flutter's form

- Good, because it is the form the catalogs it inspired are written against.
- Bad, because the boxes, the children and the semantics nodes are three lists matched by
  position at each reader, and each of #35869, #69787 and #111931 is one of those matches.
- Bad, because a child's parent data, the dimensions and the span each hold the alignment.
- Bad, because new dimensions build the paragraph again.
- Bad, because a field's spans come from a method that may return any text (#107432).
- Bad, because `flui-painting` cannot hold the widget a `WidgetSpan` holds.
- Bad, because a selectable paragraph is cut into a fragment for each stretch between two
  placeholders, each with its own selection, and their order with the widgets' texts is read
  back from rectangles on screen within three pixels (`widgets/text.dart:1242`, `:1003`).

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
- Bad, because an ordinal names another chip after any deletion.
- Bad, because the removal has the costs option 7 lists: the store holds another text than
  the one written, and a chip's own character, written back, is removed with it.

### 7. One id for each U+FFFC of the text, in order

- Good, because the list has no offsets to shift.
- Good, because a session's edits are range replacements (`text_store.rs:193`), so removing
  U+FFFC from the text one of them inserts touches no placeholder outside its range.
- Bad, because every U+FFFC must then be a placeholder, so a pasted or composed one is removed
  from the incoming text: the store holds another text than the platform's copy of the
  document, and every offset the platform sends after it is off by one. On the web the
  platform's copy is the element's value, which the host would have to rewrite under the
  input method (`text/web.rs:363`).
- Bad, because an input method that writes back the text of a range that holds a chip, as a
  reconversion committed unchanged or cancelled does, has the chip's character removed from
  what it wrote: the chip is deleted by a write that kept it.
- Bad, because `set_text(x)` leaves a text that is not `x`, and `set_text(text())` removes
  every chip.
- Bad, because finding the placeholder at an offset counts the characters before it.
- Bad, because a field and a paragraph then treat the same character by two rules.
- Bad, because the variant that keeps a foreign U+FFFC and mints it an id gives a field
  placeholders no application inserted, each with no child to build for it, and lets a paste
  mint identities.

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

### 11. A replace that removes every placeholder of its range

- Good, because the rule has one case and guesses nothing: a placeholder is in a value only
  while no write has covered it.
- Good, because the store holds the text written.
- Bad, because a reconversion committed unchanged or cancelled writes the range's text again,
  and the chip in it becomes a visible character.
- Bad, because `set_text(text())`, and any application that edits `text()` and writes it
  back, removes every chip of the field.

### 12. A replace that keeps a placeholder where its text holds U+FFFC at the same offset

- Good, because a write of the same text keeps its chips, and the store holds the text
  written.
- Bad, because a reconversion that changes the length of the words before a chip moves the
  chip's character, so the chip is removed by a write that kept it.
- Bad, because a write whose text holds a U+FFFC at a chip's old offset by chance keeps that
  chip while it removes the others of the range, which is the wrong identity the drivers
  rule out.

### 13. The count read over the whole range of a write

- Good, because the rule has two cases and no narrowing to state.
- Bad, because the answer then depends on who writes. In a value of two chips, the old text
  less the first chip's character removes that chip when a host that diffs by the caret
  writes it (`text/ime.rs:82`), and removes both, leaving the second as a visible character,
  when `set_text` or a screen reader writes the same text.
- Bad, because the narrowing is then a rule two hosts hold and the seam does not.
- Bad, because assistive technology could not set the value of a field that holds chips
  without either losing them all or being refused.

### 14. A narrowing that always takes the shared start first

- Good, because a whole value written with one of several adjacent chips gone keeps the
  others.
- Bad, because it keeps the first ones: the text of three adjacent chips less the second
  leaves the first and the second chip's ids on the two characters, and the application
  shows the removed recipient in place of the third. The same holds for a chip and the text
  up to the next chip removed in one write. That is the wrong identity the drivers rule out,
  and nothing shows it.

### 15. A field with a placeholder is laid out as one paragraph

- Good, because `LongTextPainter` does not change, and `TextPainter` already serves spans.
- Bad, because the field then has two layouts that trade places when the first chip is
  inserted: a long message with one mention pays for the whole text on every key, which is
  the cost ADR-0492 removed, and every query of the field has two answers to keep alike.

### 16. Box sizes as part of what a text is shaped from

- Good, because the cache's key keeps its three parts.
- Bad, because a child that changes its size then costs a shaping of the whole text, which
  is what Flutter pays and the first target rules out, and a paragraph kept by the cache
  would be found only at the box sizes it was shaped with.

### 17. Each write of an input session read alone

- Good, because the store applies a write as it arrives and keeps nothing for the lock.
- Bad, because a `done` of a Wayland input method that deletes around the cursor and commits
  is then four writes (`text/linux/text_input.rs:529`): the chip it wrote back is a
  character, unless that host folds them, which is a rule one host holds.
- Bad, because a text service that calls `SetText` twice under one lock of TSF has no host
  code between the two calls to fold them, and the next host that splits an edit has to know
  the rule exists.

### 18. Ids alone, the data in a table of the application's

- Good, because the value is the text and plain ids: it is `Eq` and `Debug` by derive, holds
  no application code and nothing with a destructor.
- Bad, because the table has to outlive a chip for as long as an undo can bring it back, and
  nothing tells the application when that ends: `on_changed` says a chip left, and an
  application that deletes its record then has an id with no data when the user undoes. The
  builder from id to child has to return a view for that id. The one rule that works is
  never to delete, which is a leak the application is asked to write.
- Bad, because a listener hears `insert_placeholder` before the call returns
  (`controller.rs:1171`), so it reads a value that holds an id the application has not been
  given and has no record for. A two-step form, mint then insert, gives the application an id
  to drop on the floor.
- Bad, because the table is the second list this record removes everywhere else, and every
  catalog field has to pass a builder through to the field it wraps.

### 19. The content as a type parameter

- Good, because the content is read without a cast, and a value of one chip type holds no
  other by the compiler.
- Bad, because the parameter is on `EditingText`, the handle, the controller, the history,
  the store's document and session, the field's view and every catalog field that takes a
  controller, and each is compiled again for each content type an application uses.
- Bad, because a field with two kinds of chip needs an enum of them anyway, which is the
  cast again, written by the application.
- Bad, because a controller without chips is `TextEditingController<()>`, and a default
  parameter does not let `TextEditingController::new()` infer it at a call that names no
  type.

### 20. The content as `Rc<dyn Any>`, the child from a builder

- Good, because any type is a content with nothing to implement, and the data lives with the
  value as in option 1.
- Bad, because the child is still built somewhere else: a builder on the field has to know
  every content type it may be handed, and a value set into a field with another builder
  shows nothing for a chip that builder does not know.
- Bad, because every catalog field passes the builder through, as in option 18.

### 21. A nested text left out of the area, or kept as a text of its own

- Good, because the area's order stays a flat list and `covered`, `joined` and `position_at`
  stay as they are.
- Bad, because left out, a mention's name is missing from the message a user copies, and the
  chip is a hole in the highlight that the paragraph tints anyway (§5).
- Bad, because kept as a text of its own, the name is copied on a line after its paragraph, a
  selection inside the paragraph skips it, and a pointer over it answers for the paragraph:
  the three results of `main` in §6's table.

### 22. `build` handed the id alone

- Good, because the content trait names one plain value and no type of the field.
- Bad, because a chip that removes itself needs a controller, and the nearest place to keep
  one is the content: the controller, its value and the content then hold each other, and the
  text, its history and every chip leak with the field.
- Bad, because that controller is the one the content was made with: a value set into another
  field shows chips whose button edits the first.

## More information

- Parley: `InlineBox` and its rules (`parley-0.14.0/src/inline_box.rs:15`, the baseline at
  `:33`), `Layout::edit_inline_box` (`src/layout/layout.rs:179`, "The changes do not apply to
  line breaks and line metrics until the layout is (re-)broken" at `:174`) and
  `place_inline_object`, which sets the box's advance at the edit (`src/layout/data.rs:323`),
  `Layout::inline_boxes` (`layout.rs:168`), `PositionedInlineBox` (`src/layout/line.rs:237`),
  the box found inside its run (`line.rs:386`), a box's parent style (`src/builder.rs:620`),
  the two assertions of a built layout (`builder.rs:596`, `:603`),
  `RangedBuilder::push_shaping_split` (`builder.rs:87`, "Currently, this also introduces a
  grapheme boundary" at `:81`), `AlignmentBaseline` (`src/style/mod.rs:138`) and
  `VerticalAlign` (`:186`); a box as a grapheme of its own in
  `parley_engine-0.14.0/src/analyzer.rs:126`. The break on each side of a box that the builder
  sets (`builder.rs:614`, `:615`, the note at `:612`), the rule `parley_engine` follows for a
  side left unset (`analyzer.rs:123`, `:147`), `RangedBuilder::set_line_break_override`
  (`builder.rs:121`), the function it takes and what the function is told
  (`parley_engine-0.14.0/src/break_overrides.rs:40`, `:11`), and the order of an override, a
  box's flags and the text's rules (`parley_engine-0.14.0/src/analysis.rs:991` to `:1006`).
  The published crate carries no changelog, so each claim about Parley here is one about
  that source.
- Run on 2026-12-25 in a scratch crate outside the repository, against Parley 0.14.0 and
  `icu_segmenter` 2.4.0 as `Cargo.lock` resolves them: a function of the type
  `LineBreakOverrideFn` that asks ICU4X's line segmenter is accepted by
  `RangedBuilder::set_line_break_override` and a layout with a box builds under it; the
  segmenter answers the pairs §3 lists as §3 lists them; a builder whose methods and `build`
  take `&mut self` compiles as a chain on a temporary and in a loop (§8); a content behind
  `Rc<dyn PlaceholderContent>` is read back as its own type through `Any` (§9).
- The two platform constants of §10 are read from the bindings the workspace pins:
  `TS_CHAR_EMBEDDED` is 65532, which is U+FFFC
  (`windows-0.62.2/src/Windows/Win32/UI/TextServices/mod.rs:15124`), and
  `NSAttachmentCharacter` is `0xFFFC`
  (`objc2-app-kit-0.3.2/src/generated/NSTextAttachment.rs:13`).
- Not read: the threads of the Flutter issues named above. They are cited by number for the
  scenario each reports, and each test of "Confirmation" pins a behaviour of FLUI's, not a
  cause in Flutter. Also not read: the code of Flutter's engine that places a `middle`
  placeholder. §3 goes by the API's documentation, and the consequence that names the
  difference from Flutter rests on it. No Flutter issue about the dry layout of an inline
  child was looked for: the dry rule of §5 follows from FLUI's own layout contract.
  Flutter's selection of a paragraph with widgets was read in the three places §6 cites and
  not run.
- Not run: `Middle` through Parley's shift, a box under a justified right-to-left line, a line
  wrapped beside a box under the override of §3 with a font, a box as a unit of a start or a
  middle ellipsis, the content widths read after an edited box, the walk of §6 with a region
  among the children, and a chip's node under a field's. The rows of "Confirmation" settle
  each; a row that fails for a cause in Parley is reported upstream and listed in
  `docs/gaps.md`, not worked around with a second placement pass.
- Not known until a device run: whether an input method removes a chip's character under one
  lock and writes it back under a later one. The store reads one lock (§10), so that chip
  returns as a character and the field's undo restores it; the remedy without an undo is an
  origin that carries ids (§10). Also not known: whether a text service under TSF splits one
  edit over two locks, which undo a chord reaches in a browser (§10), what each host's
  screen reader speaks at the U+FFFC of a field's value, and whether one that sets the value
  writes the character back. All are rows the field change owes
  (`crates/flui-native/platform-parity.toml`).
- The text family's move to ADR-0521's form and the paragraph change are two changes whose
  order this record does not fix. §5 states what each form holds, and the tests of
  "Confirmation" are written through the harness and hold in both.
- Revisit when the field gains a clipboard format of its own (a cut chip then has a value to
  return from, and the content trait gains the chip's text form), when the controller gains
  formatters (the place to remove a foreign U+FFFC), when a device run shows an input method
  that restores a chip's character across two locks, when an application's contents hold
  enough memory that the history has to bound them by size, which a size the content trait
  reports would give, when Parley's builder leaves the sides of a box to UAX #14
  (`builder.rs:612`), where §3's override goes, or when a paragraph needs a box the text
  flows around: Parley's `FloatedBox` is the form, and it is a second kind of box, not a
  placeholder.
