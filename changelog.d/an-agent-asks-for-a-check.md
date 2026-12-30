### Added

- **`flui-cli`**: `app_check` of `flui mcp`, or `flui drive app check`, asks a `flui run --agent` for what
  `flui check` reports: the score, the failures with a test each, the late frames, the screen defects and
  the memory that stays. A check that follows one of the same run says what is new since the last that went on
  to its end and was not worse than its own measure.
- **`flui-protocol`**: `app.check`, protocol 0.97: `check::CheckParams` and `check::CheckReport`.

### Changed

- **`flui-driver`**: the time `Explore` takes to shorten a failure is no longer part of `Explore::lasting`, so
  a failure found early leaves the search its time.
- **`flui-cli`**: `app.explore` tells 50 steps of a failure at most and counts the rest under `more_steps`, and a
  test of up to 32 KiB, so that an answer fits what the endpoint keeps for a client.
