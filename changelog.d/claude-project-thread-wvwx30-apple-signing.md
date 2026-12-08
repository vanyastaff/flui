### Added

- **`flui-cli`**: `flui build ios` and `flui build macos` (and `flui build desktop` on a Mac)
  sign the bundle with the certificate `flui.toml`'s `[signing.apple]` names (`identity`, `team`,
  `ios_profile`, `macos_profile`). The entitlements carry the App ID, the team, the profile's
  `get-task-allow` and an `applinks:` entry for each associated domain the application declares,
  so a universal link can open it
  ([ADR-0307](/docs/adr/ADR-0307-platform-declarations-are-crate-metadata.md)). The profile is
  decoded with `security cms -D` and checked for its team, App ID, expiry and every claimed
  entitlement before anything compiles; nested code is signed before the bundle, never with
  `--deep`, a Mac certificate adds the hardened runtime and a secure timestamp, and
  `codesign --verify --strict` checks the result. A Simulator bundle is signed ad hoc; a device or
  Mac bundle without an identity is left unsigned, and the build says so.
- **`flui-cli`**: `flui build ios|macos --dry-run` prints the signing plan, each command and the
  entitlements plist, and compiles nothing. The `--json` artifact of an Apple bundle states
  `signing` as `signed`, `ad-hoc` or `unsigned`.
- **`flui-cli`**: `flui doctor --domains` checks that the `apple-app-site-association` names the
  application under `[signing.apple] team` when `flui.toml` sets it.
