### Added

- **`flui-cli`**: `flui drive session start` keeps one connection to the app for the `flui drive`
  commands after it, so a paused clock, a perf span or a key held down is still there for the next
  command. `flui drive session holds` lists what they left and `flui drive session stop` lets it go.

### Changed

- **`flui-cli`**: `flui drive recording start` and `flui drive events subscribe` are refused with what
  does the work instead, `flui record` and `flui drive wait until`: their events reach the connection
  that asked, and no command stays to read them.
- **`flui-driver`**: a `Driver` asks the other end for every method its hello lists, those a driver
  composes included: `session.close` over a connection to a drive session ends that session.
- **`flui-driver`**: `Driver::set_reply_budget` sets how long an answer may take past what its call
  holds, for another end that makes its calls one at a time.
- **`flui-cli`**: an `app.reload` that the run took and could not finish is still answered
  `shutting_down`, now with the effect `may_have_run`, which a `Driver` reads as `Error::PartlySent`.
  A reload the run never took has no effect.
