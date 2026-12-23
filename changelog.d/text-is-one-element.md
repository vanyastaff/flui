### Changed

- **`flui-widgets`**: a `Text` is one element that owns its paragraph; it no longer builds a
  `RichText` below it. It joins the `SelectionArea` around it as itself, so a text under a `GlobalKey`
  keeps its paragraph as it moves into an area, out of one or between two.
- **`flui-widgets`**: `Text::on_link` answers a `LinkedText`, the view that holds the tap recognizers
  and the focus stops of the links. It comes last in the chain: `style`, `align`, `direction` and
  `max_lines` are the `Text`'s.
- **`flui-view`**: `RenderViewState::child` answers `impl Into<Child>` and has a default without a
  child, so a `StatefulRenderView` can own a render object that takes none.

### Added

- **`flui-view`**: `RenderObjectContext::depend_on_field` reads an inherited value by the fields a
  render object is configured by.
- **`flui-objects`**: `RenderParagraph::set_anchor` publishes the paragraph's id in a `SubtreeAnchor`,
  and `RenderParagraph::plain_text` answers its flattened text.
