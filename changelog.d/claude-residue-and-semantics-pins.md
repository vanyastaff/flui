### Fixed

- `Tester::finish` in `flui-testing` passes for a test whose application closed its own window: the end's settle waits on the host's own list of timers and background work, and the audit, which has no tree left to read, is not run, where both failed with "the window has closed" and the test had to end with `finish_unchecked`.
