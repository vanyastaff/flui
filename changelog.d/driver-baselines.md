### Added

- **`flui-cli`**: a test that passes though this machine could not verify a reference it holds says so: `unverified` of
  its `test.case`, and the property `flui.unverified` of its case in the file of `flui test --junit`.
- **`flui-driver`**: `pixels::Baselines` holds a capture by the one policy of references
  ([ADR-0610](/docs/adr/ADR-0610-what-a-test-run-would-change-waits-in-one-store-and-is-taken-as-it-was-seen.md)).
  `flui test --bless` or `FLUI_BLESS=1` writes the baselines that are missing or differ, and the test passes, under `CI`
  too, as for goldens; without it nothing is written beside a baseline, and what differs waits for
  `flui test --review`. `Baselines::new` reads the environment, and `Baselines::held_by` takes a run of its own.

### Changed

- **`flui-driver`**: `references_accept` and `references_refuse` take at most 100 changes a call from a model, and
  their answer has each of them within the bytes of any other.
