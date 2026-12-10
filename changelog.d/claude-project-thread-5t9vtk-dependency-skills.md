### Added

- **`flui-cli`**: `flui skills sync` copies the agent skills an app's FLUI dependencies ship
  under `skills/`, such as `flui-material`'s and `flui-cupertino`'s, into `.agents/skills`,
  where the app's agent reads them, and removes the copies of packages the app no longer depends
  on. `flui analyze` fails on a copy that differs from the version the app resolves now and lists
  the shipped skills that have no copy yet.
