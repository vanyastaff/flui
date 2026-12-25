### Added

- `flui-semantics`: `SemanticsDiagnostic::MalformedTree` with its `TreeDefect`, and
  `SemanticsDiagnostic::AmbiguousFocus`: the frame driver reports a semantics tree that cannot be
  published, or one where several nodes claim focus, as it reports an author's mistake.

### Changed

- `flui-testing`: a frame whose semantics tree has a defect, or several nodes that claim focus,
  fails like one that leaves an attribute unpublished. A defect that lasts fails the first
  frame that shows it, not each one after; as before, a frame that failed otherwise drops what its
  publication found.

### Fixed

- `flui-semantics`: a malformed semantics tree is no longer logged while the pipeline is borrowed. A
  `tracing` subscriber that read the window from that event found it busy, and its panic unwound
  through an agent's read; a read now answers that the tree is malformed and logs nothing.
