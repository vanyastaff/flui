### Added

- `TrackCadence::shows_rest_from` says from when on a picture shows a motion track at rest.

### Fixed

- `Tester::settle`, a scenario's waits and a development client's wait for an idle application
  answer once the first tick that shows the motion tracks at rest is due. They answered when the
  last track settles, up to a refresh before that tick.
