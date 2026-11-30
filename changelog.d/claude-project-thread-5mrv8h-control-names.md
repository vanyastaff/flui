### Added

- `Switch::semantic_label` and `Radio::semantic_label` (`flui-material`): the label of the
  control's own node, as `Checkbox::semantic_label`.
- `Chip::delete_button_label` and `FilterChip::delete_button_label` (`flui-material`): the label
  of the chip's delete button.

### Fixed

- A material `Switch` or `Radio` can be named on its own node, with the new `semantic_label`
  that `Checkbox` already has. Each forms its node on its well, so a `Semantics` label around it
  formed a second node and left the control unnamed, where Flutter 3.50.1's `Switch` and `Radio`
  (a `Semantics` that is no container) take the label of a `Semantics` around them; and a
  `MergeSemantics` that names one drops its `identifier`, which names only the node the control
  forms (ADR-0240).
- A chip's delete button can be named: `Chip::delete_button_label` and
  `FilterChip::delete_button_label` name its node, as Flutter 3.50.1's
  `deleteButtonTooltipMessage` names the delete button's `Semantics(button: true, label: …)`.
  Without it every chip with `on_deleted` had an unnamed button no reader could announce;
  without the label it still has, since no localization supplies Flutter's fallback
  (`MaterialLocalizations.deleteButtonTooltip`).
