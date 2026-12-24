### Added

- **`flui-protocol`**, **`flui-runtime`**: `inspect.render_tree` says where the window shows each
  render object (`InspectNode::shown`): its box and the part of it that no clip cuts away, in window
  coordinates, its opacity, and its place in the paint order. A client can find what lies under a
  point of a screenshot, or outline a render object on it, without asking the app again.
- **`flui-view`**: a widget in `inspect.widget_tree` names the module that declares its view
  (`module`, at the level `detail`), so a tool can tell an application's own widgets from a library's.
- **`flui-testing`**: `scenario::Tester::inspect_widget_tree` and `inspect_render_tree` read a tree as
  an agent does.

### Changed

- **`flui-rendering`**: `PipelineOwner::presented_nodes`, `PresentedNode` and `PresentedKind` need no
  feature (they needed `testing`). A node whose paint panicked is the filled box the frame shows,
  without its effects and its children.
- **`flui-view`**: `testing::seam::build` takes the `WidgetsBinding` in place of its `ElementTree`,
  and the widget tree is inspected through `WidgetsBinding::inspect_elements` alone: `ElementTree` by
  itself, which does not hold the rows of a lazy list, no longer implements `InspectTree`.

### Fixed

- **`flui-view`**: `inspect.widget_tree` and the frame captures of `flui-testing` hold the rows of a
  list that builds them as they scroll into view. Such a list looked empty.
- **`flui-runtime`**: an inspected render object no longer names itself among its links.
- **`flui-rendering`**: `PipelineOwner::presented_nodes` places a node whose transform follows a track
  where the track comes to rest, as it places the node's children, and gives a sliver with a cross
  extent of its own that extent.
