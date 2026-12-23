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
