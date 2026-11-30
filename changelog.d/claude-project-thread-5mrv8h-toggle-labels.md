### Fixed

- A material `Switch` or `Radio` can be named on its own node, with the new `semantic_label`
  that `Checkbox` already has. Each forms its node on its well, so a `Semantics` label around it
  formed a second node and left the control unnamed, where Flutter 3.50.1's `Switch` and `Radio`
  (a `Semantics` that is no container) take the label of a `Semantics` around them; and a
  `MergeSemantics` that names one drops its `identifier`, which names only the node the control
  forms (ADR-0240).
