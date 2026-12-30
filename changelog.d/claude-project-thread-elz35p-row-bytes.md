### Changed

- A `Semantics` widget and its render object share one `SemanticsConfiguration`: a node that
  names or measures something keeps 264 bytes less.
- `RenderSemanticsAnnotations::from_configuration` takes a `SemanticsConfiguration` or an `Rc` of
  one, `configuration()` returns a `Cow` that holds the routed actions, and `with_routed_actions`
  with the new `RoutedActions` replaces `with_action_route`.
