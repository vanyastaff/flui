### Changed

- **`flui-protocol`**: protocol 0.66. A tree is one list, `nodes`, in reading order, and each node says
  its `depth`, where it held its `children`: `Tree` and `InspectReading` lose `roots` and `count`,
  `Node` and `InspectNode` lose `children`. `flui_protocol::tree::Preorder` is that list, and refuses
  one no tree is written as; a `Place` in it answers `node`, `depth`, `children` and `subtree`, and
  `PreorderWriter` writes one node at a time. `Tree::new`, `outline`, `outline_within` and
  `normalized_outline` take it.
- **`flui-protocol`**: an inspected node's `id`, its `links` and `InspectParams::root` are an
  `InspectHandle`, and so is the `node` of an `InspectValue::Link`, which was a bare text. A root that is
  gone is named in the refusal with the kind `inspect_node`.
- **`flui-foundation`**: a layer's `Link` is written with its scene first, `l7:4.2:3`, where it was
  `l4.2:3@7`. `NodeRef` is gone, and `ParseRefError` is `ParseLinkError`: a call names its window beside
  the node.
- **`flui-testing`**: `scenario::tree::children_of` answers the nodes by reference, and the reading of
  `Tester::inspect_render_tree` holds a `Preorder`. `flui::testing` names `InspectHandle`, `Preorder` and
  `Place`.
- **`flui mcp`**, **`flui drive`**: the nodes of an inspected tree carry the mark of their run
  (`r12@7f2m`) as elements do, so one read before a restart is refused after it.
- **`flui-desktop-mcp`**: `accessibility_tree` with `format: json` answers `nodes`, the same list, where
  it answered nested `roots`.

### Fixed

- **`flui-driver`**, **`flui mcp`**, **`flui drive`**: reading a window or an inspected tree nested about
  60 deep ended the connection, since a reader of JSON follows 128 levels. The depth of a tree is no
  matter now; an inspection still stops at its node budget and says so (`truncated`).
- **`flui-driver`**: a replay of a trace that read an inspected tree takes the replay's own nodes for the
  recorded ones, where it stopped at the first that was numbered otherwise. Where two answers hold lists
  of different lengths it names the first place they differ, not both lists.
