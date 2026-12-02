### Removed

- `Checkbox::semantic_label` and `Slider::label`, which only set the control's accessible name:
  wrap the control in `Semantics::new().label(…)`, which names the control's own node
  (ADR-0407).
