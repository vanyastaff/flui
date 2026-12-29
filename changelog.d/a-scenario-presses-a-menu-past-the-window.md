### Added

- **`flui-testing`**, **`flui-runtime`**: a scenario's pointer verbs, and those of a development agent, reach an
  item of a menu that stands past its window's edge. The pointer is on the popup there, as a system's is: it
  leaves the window for it, and a contact or a scroll in phases begun on the popup stays its own.

### Changed

- **`flui-runtime`**: the input journal names a point pressed on a popup where it is in the window, where it
  gave the popup's own coordinates.
- **`flui-semantics`**: `SemanticsNode::is_popup_page` says that a node is the page of a popup, whose own rect
  and not the window's cuts what is on it. `SemanticsOwner::audit_unreachable` reads it and takes no `on_popup`.

### Removed

- **`flui-rendering`**: `PipelineOwner::is_on_popup`, for `SemanticsNode::is_popup_page`. The capture of a semantics tree shows it as `popup_page`.

### Fixed

- **`flui-semantics`**: the `target_size` rule of an audit judges a control on a popup past the window, and the `unreachable` rule finds one past the page of its popup.
