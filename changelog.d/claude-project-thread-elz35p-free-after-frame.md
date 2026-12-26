### Changed

- A removed element drops its state, and the values its `provide` published, as the last step of its removal and before its view; `ElementBase::drop_state` is that step (ADR-0541 §1).
- `InheritedView::Data` need not be `Clone`: an inherited element reads its view's data and keeps no copy of it.

### Removed

- The field `InheritedBehavior::data`: call `InheritedBehavior::data()`.
