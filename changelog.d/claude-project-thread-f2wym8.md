### Changed

- `Semantics::label` around a control names that control's own node, whatever the control: a
  `Switch`, `Checkbox`, `Radio`, `CupertinoButton` or `ListTile` joins the annotation, as in
  Flutter 3.50.1, and a button, a chip or a `FloatingActionButton` takes a `Semantics` that holds
  nothing else, where Flutter would publish the label as a second node with no action above the
  button. The label reads before the control's own text ("Send Go"). A `Semantics` over a control
  and other content stays a node above them, and a button or chip stays apart from the content
  beside it (ADR-0407).
- A disabled control no longer joins a node that offers a user action of its own: in a tappable
  row it keeps its own disabled node, and the row keeps its tap (ADR-0407).
- A semantics configuration absorbed into another node gives that node its identifier when the
  node has none of its own, so a control's `identifier` survives joining the `Semantics` that
  names it. Outside a `MergeSemantics`, a configuration whose identifier differs from the node
  above it forms a node of its own and keeps it. A control that joins its row now names the row,
  so a row template that repeats the control's identifier in every row reports a sibling clash:
  name each row instead (ADR-0407).
