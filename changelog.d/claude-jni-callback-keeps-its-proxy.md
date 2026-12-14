### Fixed

- On Android, a platform callback (a dialog's buttons, the system back gesture) no longer risks its native state being released while the callback runs: `FluiCallback.called` is an instance method, so the call holds the callback until it returns.
