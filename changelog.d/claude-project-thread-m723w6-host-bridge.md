### Added

- `flui-testing`: a test plays the Android Activity a service starts requests on. `TestWindow::activity` and `HeadlessWindow::with_activity` take a `ScriptedActivity`, whose `answer`, `end` and `finish` give what another application, the platform or a replaced Activity would, under the Android host's rules; `ScriptedAnswer::with_intent` answers with an `Intent`.
- `flui-testing`: `close_conformance` holds the rules a close, a quit and a session end keep on every host, and the headless host and the runner of `flui-app` both run them.
