### Added

- **`flui-objects`**: `RenderParagraph::set_leaders` and `RenderEditable::set_leaders` publish any
  number of places in the text (`TextLeader`: a range or a caret, `AnchoredText`) under layer links,
  each with its ends and its boxes; a selection's touch handles follow them
  ([ADR-0553](/docs/adr/ADR-0553-a-place-in-a-text-is-a-leader-in-the-scene.md)).
- **`flui-layer`**: `LeaderLayer::translate_offset`.

### Changed

- **`flui-rendering`**: `PaintContext::with_leader` takes a `LeaderLayer`, whose offset is from the
  painting node, in place of a link and a size.
