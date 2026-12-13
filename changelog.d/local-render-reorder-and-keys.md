### Changed

- `flui-view`: localized post-build render-child reordering to dirty render parents' direct frontiers in top-down depth order instead of walking the full element tree after any build drain with an insertion or reconciliation.

### Fixed

- `flui-view`: checked cross-presentation active builds in `WriterSource::check_context`, routed composite `GlobalKey` state visits by key without per-id cache retention or cross-presentation `ElementId` collisions, and refreshed relocated subtrees' depths and inherited scopes before reactivation schedules inherited-dependency rebuilds during a `GlobalKey` retake.
