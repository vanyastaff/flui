### Changed

- A removed element drops its state, and the values it provided, as the last step of its removal and before its view; `ElementBase::drop_state` is that step (ADR-0541 §1).
- `InheritedElement::data` reads the view's data, which an inherited element no longer copies at each update.
