### Added

- **`flui-cli`**: `flui test --review` shows each reference (a golden, a layout) a run found to differ, with its numbers
  and the files of before, after and difference, and accepts or refuses it alone, without running a test.
  What is accepted is what was shown, byte for byte what `--bless` writes. Under CI or without a terminal it
  lists them and exits 1 while any waits
  ([ADR-0610](/docs/adr/ADR-0610-what-a-test-run-would-change-waits-in-one-store-and-is-taken-as-it-was-seen.md)).
- **`flui-foundation`**: `testing::references::ReferenceRun::differs` leaves such a change for the review, in the
  directory `FLUI_PENDING_REFERENCES` names, which `flui test` sets.

### Changed

- **`flui-foundation`**: `testing::references::ReferenceRun::settled` takes the place of `log`, and withdraws a
  change that no longer differs.
