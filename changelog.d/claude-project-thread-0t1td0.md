### Added

- **`flui_view::StatefulRenderView` and `RenderViewState`**: a view whose one element holds a
  state and a render object. The view creates the object from the state; the state configures it
  from the second build on, publishes values to the subtree and builds the child (ADR-0322 §4,
  ADR-0494).
  `impl_stateful_render_view!` writes the `View` implementation.
