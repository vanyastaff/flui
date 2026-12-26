### Added

- **`flui-widgets`**: widgets among the words of a text. `InlineContentBuilder` puts them in a span tree at any
  depth (`widget`, `widget_aligned`, `styled`, `nested`) and builds the `InlineContent` that `Text::rich` and
  `RichText::new` take. A widget is laid out on the line as one character is, keeps its state while the text around
  it changes, is not scaled by the text's sizing, and is not shown where a line limit or an ellipsis takes its place
  ([ADR-0452](/docs/adr/ADR-0452-a-paragraph-lays-out-the-boxes-its-spans-embed-and-an-editing-value-holds-its-placeholders.md)).
- **`flui-widgets`**: a link can hold a widget (`InlineContentBuilder::nested` with a linked span), and nothing else. It
  is tapped, hovered and focused over the widget's box, except where the widget takes the pointer itself.
- **`flui-widgets`**: a `Text` inside a widget among another text's words is selected, copied and stepped through by
  the keys at its place in the sentence, under a `SelectionArea`.
- **`flui-objects`**: `RenderParagraph` lays out, paints, hit tests and announces one child for each measured
  placeholder of its spans.
- **`flui-view`**: `RenderViewState::children`, for a render view with state whose render object takes several
  children. By default it answers the one of `child`. `ChildViews` converts from a `Child` and from a `BoxedView`.
- **`flui-semantics`**: `SemanticsRegions::among_children`, regions read between a host's children, each an
  `InterleavedRegion` that names the child it is read before.
- **`flui-rendering`**: `BoxIntrinsicsContext::child_dry_layout` and `child_dry_baseline`, and
  `PipelineOwner::presents_to_semantics`, whether the nodes between two of the tree present the lower one to
  assistive technology.
- **`flui-objects`**: `RenderParagraph::clip`, the box a paragraph clips its text and its children by.
- **`flui-painting`**: `InlineSpan::placeholders` and `PlaceholderOrdinal::index`.

### Changed

- **`flui-widgets`**: breaking: `Text::rich` and `RichText::new` take `impl Into<InlineContent>`. A `TextSpan` and an
  `InlineSpan` convert as before; a call that passes the result of an inferred `.into()` names its type.
- **`flui-widgets`**: a drag, a press or a key that ends in a text inside another text's widget works on that text,
  and `SelectedText::text` has no line break beside it.
- **`flui-objects`**: breaking: `RenderParagraph` takes any number of children (`Arity` is `Variable`), and fails its
  layout when they are not as many as its measured placeholders.
- **`flui-semantics`**: breaking: `SemanticsRegions` has a field more, `among_children`.
- **`flui-semantics`**: `SemanticsOwner::document_texts` lists a text nested in another text, after that one. It listed
  the outer one alone.
- **`flui-painting`**: `InlineSpan::to_semantics_text` leaves a placeholder out. It read as a U+FFFC.

### Fixed

- **`flui-widgets`**: an empty text between the ends of a `SelectionArea`'s selection is highlighted once it has words.
  They were copied and not highlighted.
