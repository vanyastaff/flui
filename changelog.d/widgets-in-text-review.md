### Fixed

- **`flui-objects`**: a routed link that holds a box of a stated size alone, or words that are silenced, is
  published below its paragraph, and such a link around a box is a text of a `SelectionArea`. The link was
  published without its paragraph.
- **`flui-rendering`**: `PipelineOwner::presents_to_semantics` answers `true` for a node that leaves its own subtree
  out of semantics, or whose paint panicked: both keep out what is below the node, and the node is read.
- **`flui-widgets`**: under a `SelectionArea`, the keys step into the texts inside the widgets of a text whose words
  are silenced, and out of them to the text around it. They stopped in the silenced text or stepped over what was in
  its widgets, and a copy joined two such texts with no space.
- **`flui-painting`**: a box millions of pixels tall that an ellipsis hides moves the baseline of its line no more.
