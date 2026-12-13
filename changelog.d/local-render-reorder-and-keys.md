### Changed

- `flui-view`: localized post-build render-child reordering to dirty render parents' direct frontiers in top-down depth order instead of walking the full element tree on every insertion or reconciliation.

### Fixed

- `flui-view`: checked cross-presentation active builds in `WriterSource::check_context`, stopped composite `GlobalKey` element visits from falling through to sibling presentations after an element unmounts, and refreshed relocated subtrees' depths and inherited scopes before reactivation schedules inherited-dependency rebuilds during a `GlobalKey` retake.
