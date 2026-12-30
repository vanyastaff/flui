### Changed

- A `Semantics` widget and its render object share one `SemanticsConfiguration` instead of
  holding one each.
- `RenderSemanticsAnnotations::from_configuration` takes a `SemanticsConfiguration` or an `Rc` of
  one, and `configuration()` returns a `Cow` that holds the routed actions. The new
  `RoutedActions` carries a route with the actions it offers.
