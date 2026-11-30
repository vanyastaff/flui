### Changed

- `Semantics::label` around a `Switch`, `Checkbox`, `Radio`, `CupertinoButton` or an enabled
  `ListTile` names that control's own node, as in Flutter 3.50.1: their semantics are no longer a
  container of their own and join the annotation above them, a disabled toggle included. Buttons,
  chips, a chip's delete button and a disabled `ListTile` stay nodes of their own (ADR-0407).
- A semantics configuration absorbed into another node gives that node its identifier when the
  node has none of its own, so a control's `identifier` survives joining the `Semantics` that
  names it. Outside a `MergeSemantics`, a configuration whose identifier differs from the node
  above it forms a node of its own and keeps it. A control that joins its row now names the row,
  so a row template that repeats the control's identifier in every row reports a sibling clash:
  name each row instead (ADR-0407).
