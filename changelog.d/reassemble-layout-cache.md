### Fixed

- **A hot reload could keep a layout answer the old code gave** (`flui-rendering`):
  `PipelineOwner::reassemble` marked every render object for layout but kept each one's layout
  cache, so a parent laid out after the reload read a memoized intrinsic size, dry layout or
  baseline of its child under the same key, computed by the code the reload replaced. A
  reassemble now discards every node's layout cache.
- **A hot reload did not retry a layout that had failed** (`flui-rendering`): a render object
  whose layout failed until it was poisoned stayed poisoned through the reload that fixed its
  code, so the pass after the reload skipped it and it kept its stand-in size until something
  else invalidated it. A reassemble now lifts every node's layout poison.
