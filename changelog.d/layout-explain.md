### Added

- **`flui-cli`**: `layout_explain` in `flui mcp --caps layout`, `flui drive layout explain`: how far an
  element's content is off the centre of the box drawn around it, or one element from another, and
  the gaps between it and its neighbours, in logical pixels of what is drawn. Each distance is taken
  apart by whose doing it is: `6 right by RenderPadding r31 (padding=left 16 right 4) at
  src/toolbar.rs:25:9` (ADR-0582).
- **`flui-testing`**: `Tester::explain` and `Tester::explain_against` answer the same in a test.
- **`flui-protocol`**: version 0.91, the method `layout.explain` in the tier `layout`, and its
  types in `layout`.
- **`flui-rendering`**: `PipelineOwner::standing` is that answer for a render object of the last
  frame.
- **`flui-painting`**: `ShapedParagraph::letters`, the box of a text from its capitals to its
  baseline.

### Changed

- **`flui-cli`**: a project made by `flui create` registers `flui mcp` with `--caps control,layout`.
  An older `.mcp.json` needs the same arguments to list `layout_explain`.
