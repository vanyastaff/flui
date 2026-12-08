### Fixed

- A global-shortcut event is no longer lost to a `ShortcutBinding::next` call whose completion was dropped before the event arrived: it goes to the next waiting call, or is queued.
- A shortcut binding holds at most `ShortcutFeed::MAX_WAITING` waiting `next` calls; past it the oldest ends with `Abandoned::ProviderDropped`.

### Added

- `Resolver::try_resolve` and `Resolved`: a provider sends a value under its own lock, gets it back when the completion was dropped, and settles the completion after the lock.
