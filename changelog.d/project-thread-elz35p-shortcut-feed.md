### Fixed

- A global-shortcut press no longer goes to a `next()` call its caller dropped: the press passes to the next waiting call or is queued.
- A shortcut binding holds at most `ShortcutFeed::MAX_WAITING` waiting `next()` calls; past it the oldest ends with `Abandoned::ProviderDropped`.

### Added

- `Resolver::try_resolve`, which hands the value back when its completion was dropped.
