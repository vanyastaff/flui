### Fixed

- **A hot reload could keep a layout answer the old code gave** (`flui-rendering`):
  `PipelineOwner::reassemble` marked every render object for layout but kept each one's layout
  cache, so a parent laid out after the reload read a memoized intrinsic size, dry layout or
  baseline of its child under the same key, computed by the code the reload replaced. A
  reassemble now discards every node's layout cache.
