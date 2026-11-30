### Fixed

- **A render object whose reload hook panicked cut the hot reload short** (`flui-rendering`):
  `PipelineOwner::reassemble` ran each object's `reassemble` hook before marking that object, so
  a hook that panicked left its node and every node after it unmarked, with the layout cache
  and the layout poison the reload was to clear, and their hooks never ran. Every node is now
  marked first, each hook runs even when an earlier one panicked, and the first panic is raised
  once the last hook has returned.
