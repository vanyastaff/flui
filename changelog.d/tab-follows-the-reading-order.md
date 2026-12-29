### Added

- **`flui-widgets`**: `Semantics::reading_rank` and `SliverSemantics::reading_rank` say where a widget is
  read among its siblings, by a screen reader and by Tab alike: a lower rank first, equal ranks as they
  are declared. A render object answers `RenderBox::reading_rank` or `RenderSliver::reading_rank`.
- **`flui-foundation`**, **`flui-rendering`**: `ReadingPlace` and `PipelineOwner::reading_place`, where a
  render object stands in the reading order, with semantics on or off.
- **`flui-protocol`**, **`flui-semantics`**: `audit.screen` runs the rule `focus_order`: a step of Tab back to
  what is read earlier. Every `Tester` test ends with it.

- **`flui-semantics`**, **`flui-objects`**, **`flui-interaction`**: a semantics node names the focus node it stands
  for (`SemanticsConfiguration::set_focus_node`, `TextLinkRoute::with_focus_node`), and
  `FocusManager::traversal_order` lists the nodes Tab visits. `FocusNodeId` lives in `flui-foundation`.

### Changed

- **`flui-widgets`**, **`flui-interaction`**: Tab visits the controls in the order the screen is read, as they
  are declared and ranked, and no longer by where they are drawn (ADR-0575). A scroll offset, a pinned
  header, a popup or the text direction does not change where it goes next. A layout declared in another
  order than it is shown in gives its children a `reading_rank`; arrow keys stay geometric.
- **`flui-interaction`**: `FocusTraversalPolicy::order` takes the nodes alone, without a text direction, and
  `ReadingOrderPolicy` orders by `FocusNode::reading_place`. A node's position is a `FocusPosition`:
  `FocusNode::register_position`, `set_position` and `clear_position` replace the `rect_provider` names. A closure
  that answered a rectangle is `RectOnly(closure)`, and Tab comes to such a node after every one that has a place.
- **`flui-material`**, **`flui-cupertino`**: the bar of a page is read and tabbed before its body, inside a
  nested `Scaffold` too.

### Removed

- **`flui-semantics`**: `SemanticsSortKey`, `SemanticsConfiguration::{set_sort_key, sort_key}` and
  `SemanticsError::InvalidSortKey`; `Semantics::sort_key` of `flui-widgets`. A rank belongs to the child of
  one parent and does not reach past it.
- **`flui-interaction`**: the alias `RectProvider`, and the text direction of a `FocusScopeNode`.
