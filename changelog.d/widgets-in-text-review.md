### Fixed

- **`flui-objects`**: a routed link that holds a box of a stated size alone, or words that are silenced, is
  published below its paragraph, and such a link around a box is a text of a `SelectionArea`. The link was
  published without its paragraph.
- **`flui-rendering`**: `PipelineOwner::presents_to_semantics` answers `true` for a node that leaves its own subtree
  out of semantics, or whose paint panicked: both keep out what is below the node, and the node is read.
- **`flui-widgets`**: under a `SelectionArea`, the keys step into the texts inside the widgets of a text whose words
  are silenced, and out of them to the text around it. They stopped in the silenced text or stepped over what was in
  its widgets, and a copy joined two such texts with no space.
- **`flui-widgets`**: with semantics off, a text whose words are silenced (`semantics_label` set to `""`) is no text
  of its `SelectionArea`, as with semantics on. The keys stopped in it and a copy wrote its words.
- **`flui-objects`**: `RenderParagraph::is_document_text` says whether a paragraph's text is one that assistive
  technology reads.
- **`flui-painting`**: a box millions of pixels tall that hangs from the top of its text (`PlaceholderAlignment::Top`)
  and that an ellipsis hides moves the baseline of its line no more. Aligned otherwise, a hidden box holds the line
  in place up to 100 000 pixels, and a taller one still rounds it off.
