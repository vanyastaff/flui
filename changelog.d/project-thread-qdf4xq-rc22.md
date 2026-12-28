### Added

- **`flui-widgets`**: the value of a text field holds placeholders, each with what the application inserted it for.
  `TextEditingController::insert_placeholder` takes a `PlaceholderContent` and puts one U+FFFC in the text;
  `value` answers an `EditingSnapshot`, from which `placeholders`, `placeholder` and `segments` read the contents back
  as their own types; `set_value` and `with_value` put a value in a field, and `remove_placeholder` takes one
  placeholder out. A placeholder stays through an edit, a composition or a whole new text that hands its character
  back, an undo brings a deleted one back with its id and content, and copied text leaves placeholders out
  ([ADR-0452](/docs/adr/ADR-0452-a-paragraph-lays-out-the-boxes-its-spans-embed-and-an-editing-value-holds-its-placeholders.md)).
- **`flui-widgets`**: a text field shows a widget at each placeholder of its value, built by
  `PlaceholderContent::build` with a `PlaceholderHandle` that takes the placeholder out while the field takes edits
  (`takes_edits`). The widget keeps its state through the edits around it, is read by assistive technology as a node
  under the field's, and scrolls with the text, or into view when it takes the focus. An obscured field masks it and
  builds none, and one in a disabled field takes no input.
- **`flui-objects`**: `RenderEditable` takes children: `set_text` and `with_placeholders` name the byte offsets they
  stand at.
- **`flui-painting`**: `LongTextPainter::placeholders` and `placeholder_rects`.
- **`flui-widgets`**: `EditingText`, the value itself, which `replace` and `insert_placeholder` change.

### Changed

- **`flui-widgets`**: a value set by assistive technology is one step of a field's undo history, and keeps the steps
  before it. It ends a composition first, as a paste does. It began a new history and dropped what was composed.
- **`flui-objects`**: `RenderEditable::set_text` takes the offsets of the text's placeholders between the text and its
  style; a text without any passes `&[]`.
  Its `Arity` is `Variable`, where it was `Leaf`: a tree or a `RenderView` that mounts it takes its children.
- **`flui-objects`**: a `RenderEditable` of one line scrolls sideways by the `ScrollPosition` it is given with
  its lines, as one of many lines scrolls by it, where it kept an offset of its own. A position moved from
  outside stays until the caret or the text changes.
