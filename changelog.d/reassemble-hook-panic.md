### Fixed

- **A panic during a render tree's reassemble left the rest of the tree unreloaded**
  (`flui-rendering`): `PipelineOwner::reassemble` ran each object's `reassemble` hook before
  marking that object, and delivered the host's wake from inside its loop, so a hook or a wake
  that panicked left its node and every node after it unmarked, with the layout cache and the
  layout poison the reload was to clear, and the later hooks never ran. Every node of the tree
  is now marked whatever panics, each hook runs even when an earlier one panicked, and the
  first panic is raised once the last hook has returned. The runtime still stops at the first
  presentation whose reassemble raises.
