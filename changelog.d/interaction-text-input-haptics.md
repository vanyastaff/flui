### Fixed

- **`flui-interaction`**: `TextInputOwner::run_deferred_grants` and `TextInputOwner::dispatch` now leave parked failures, deferred composition completions, and retired stores untouched while withdrawn until teardown, and a pull-host focus leave after an in-callback close keeps the store serving long enough to flush queued commits.
- **`flui-interaction`**: `TextInputOwner` now retries `TextStoreHost::focus_store(None)` and `PlatformTextInput::set_ime_allowed(false)` at close or `Drop` when an earlier detach unwound, and tracks push-platform enable transitions with monotonic epochs so a stale `set_ime_allowed(true)` cannot overwrite newer state.
- **`flui-interaction`**: `HapticsHost::next_wake` and `Debug` formatting of `HapticsHost` and `TextInputOwner` now release `RefCell` borrows before calling clocks or formatters, and `PrimaryClaims::claim` returns the unadmitted `SelectionText` on claim-number exhaustion so callers drop it outside backend borrows.
