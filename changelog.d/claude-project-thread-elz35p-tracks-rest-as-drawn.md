### Added

- `TrackCadence::shows_rest_from` says from when on a picture shows a motion track at rest.

### Fixed

- `Tester::settle`, a scenario's waits and a development client's wait for an idle application
  answer once the window shows its motion tracks at rest. They answered at the time the last track
  settles, up to one refresh before the picture that shows it.
