### Added

- **`flui-protocol`**: an element says which commands it offers (`Node::commands`), the custom actions a
  screen reader is offered by their labels, and `element.perform_action` does one of them: `ActionName::Command`
  with `ActParams::command`. Protocol 0.72. An outline line shows them as `[commands="Archive Alice"]`, so the
  swipe of a row is one call for an agent.
- **`flui-driver`**: `Element::command` and `ElementLocator::command`; a trace's test does the command again;
  `Explore` does the commands it finds (`Mix::command`, `Gesture::Command`) and leaves out those of what
  `Explore::avoid` takes.
- **`flui-testing`**: `Tester::command` and `Tester::try_command`.
- **`flui-widgets`**: `Semantics::fallback_label` names a group that nothing in it names. `target` of
  `GestureAlternatives`, `ContextMenuArea`, `SwipeActions`, `Draggable` and `DropTarget` gives it to the row it
  offers commands on.

### Fixed

- **`flui-semantics`**: an element with no role and no label that offers custom actions, as the row of a
  `GestureAlternatives` may be, is a group for assistive technology. It was left out of the tree with all it
  offers. A row that offers commands and takes a press now needs a name, from its content or its `target`: the
  `unnamed` finding of the audit names one that has none.
- **`flui-driver`**: an exploration no longer calls steps the fewest (`Found::is_minimal`) when its time to
  shorten them ended in the run that would have told.
