### Fixed

- **`flui-widgets`**: `CarouselItemScope::listenable` also notifies after a frame whose layout
  changed an item's mask or progress, so content that reads them in build, such as
  `flui-material`'s `CarouselView` cards, no longer keeps the mask of the frame before the
  carousel came to rest.
- **`flui-interaction`**: a focus node's listeners hear a change of its `can_request_focus` that
  an ancestor's `set_descendants_are_focusable`, a scope's `set_can_request_focus` or a move under
  another parent makes, so a `Focus` widget or an `EditableText` under a route a popup covers no
  longer keeps announcing itself as focusable. A listener that panics during such a change no
  longer keeps a pending first focus from landing or a reparented attachment from following
  its node.
- **`flui-cli`**: `flui run --agent` in a browser no longer holds its relay for a full command
  wait per connection it closes: the closes and releases of the page connections it lets go of
  share one short wait each turn with the abandons it owes. A release of a late answer's page
  object that keeps timing out is given up after a few tries, an answer that holds nothing no
  longer pushes out one that does, what a call throws is released in the page, an abandon the
  browser refuses is tried again, and a client that stops as its line is refused is still
  written what the page sent before its connection broke.
- **`flui-rendering`**: a root render object that leaves the tree takes its frame node and every
  repaint boundary under it out of the retained scene at the next frame, so a window whose root
  was removed no longer keeps showing it and its scene no longer keeps those nodes, also after a
  failed paint that followed a pixel-ratio change.

### Added

- **`flui-rendering`**: under the `testing` feature, `PipelineOwner::last_semantics_assembly`
  reports what the last semantics pass committed (`SemanticsAssembly`): the whole tree or its
  grafts (`SemanticsAssemblyKind`), how many of those grafts placed a moved subtree in its own
  slot, and how many semantics nodes it built.
- **`flui-objects`**: `CarouselItemFrames::listen` subscribes to the layouts that change the
  record; its listeners run once the layout is complete.
- **`flui-protocol`** 0.42: `ReloadReport::fallback` names why `flui run` replaced the
  application's process after handing it a build it did not apply in its process
  (`ProcessFallback`: no outcome in time, settings a restart left, a failed restart, the agent's
  connection gone, an outcome the tool does not know). The terminal, the `run.reload` event of
  `--json` and `flui mcp`'s `flui_reload` carry it.
- **`flui-testing`**: the end of a `scenario::Tester` test also counts the nodes the pipeline
  left in the window's retained scene, so `left_behind` fails with `scene nodes N` when the
  unmount leaves any.
- **`flui-runtime`**: under the `testing` feature, `SceneTotals::pipeline_nodes` counts the
  nodes the pipeline published in a presentation's scene, its root and the debug overlays' nodes
  left out.
