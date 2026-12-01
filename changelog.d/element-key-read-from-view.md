### Changed

- An element's key is read from the view it holds: `ElementNode::key` borrows it
  through the element instead of returning a copy the tree made at every mount,
  update and global-key move, so keyed children no longer allocate a key per
  rebuild.
  It answers `None` for a node whose element `build_scope` has taken out to
  build, and for an element of the application's own that does not answer
  `ElementBase::current_key` (the reconciler already matched such an element as
  keyless).
