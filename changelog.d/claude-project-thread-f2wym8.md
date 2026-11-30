### Changed

- `Semantics::label` around a `Switch`, `Checkbox`, `Radio`, `CupertinoButton`, a tappable
  carousel item or an enabled `ListTile` names that control's own node, as in Flutter 3.50.1:
  their semantics are no longer a container of their own and join the annotation above them.
  Buttons, chips, a chip's delete button and a disabled `ListTile` stay nodes of their own
  (ADR-0407).
- A semantics configuration absorbed into another node gives that node its identifier when the
  node has none of its own, first wins, so a control's `identifier` survives joining the
  `Semantics` that names it (ADR-0407).
