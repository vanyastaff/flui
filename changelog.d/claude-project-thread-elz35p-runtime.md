### Added

- `CrossThreadCondvar::wait` blocks until notified with no deadline; the development agent's event and recording streams wait with it when a read's timeout overflows `Instant`.

### Changed

- `flui_runtime::testing::ScriptedSink` takes a script that need not be `Send`, so a test records what it submits in an `Rc<RefCell<_>>`.
