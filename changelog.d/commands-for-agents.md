### Added

- **`flui-protocol`**: an element says which commands it offers (`Node::commands`), the custom actions a
  screen reader is offered by their labels, and `element.perform_action` does one of them: `ActionName::Command`
  with `ActParams::command`. Protocol 0.71. An outline line shows them as `[commands="Archive Alice"]`, so the
  swipe of a row is one call for an agent.
- **`flui-driver`**: `Element::command` and `ElementLocator::command`; a trace's test does the command again;
  `Explore` does the commands it finds (`Mix::command`, `Gesture::Command`) and leaves out those of what
  `Explore::avoid` takes.
- **`flui-testing`**: `Tester::command` and `Tester::try_command`.
