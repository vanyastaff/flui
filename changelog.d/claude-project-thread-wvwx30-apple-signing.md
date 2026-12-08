### Added

- **`flui-cli`**: `flui build ios` and `flui build macos` (and `flui build desktop` on a Mac)
  sign the bundle with the certificate `flui.toml`'s `[signing.apple]` names (`identity`, `team`,
  `ios_profile`, `macos_profile`). The entitlements carry the App ID, the team, the profile's
  `get-task-allow` and an `applinks:` entry for each associated domain the application declares,
  so a universal link can open it
  ([ADR-0307](/docs/adr/ADR-0307-platform-declarations-are-crate-metadata.md)). The profile is
  read once and those bytes are decoded with `security cms -D`, checked for their platform, team,
  certificate (the one `identity` names by its SHA-1, or the one `security find-identity` finds
  under its common name as `codesign` does, must be among the profile's
  `DeveloperCertificates`), App ID, expiry and every claimed entitlement before anything compiles,
  and embedded in the bundle. The bundle is staged and signed in a scratch directory and published
  only once `codesign --verify --deep --strict` passes; nested code in Apple's code locations is
  signed before the bundle, never with `--deep`, on a Mac the code inside a framework or nested
  bundle before it, deepest first, and a Mac certificate adds a secure timestamp to every item
  and the hardened runtime to each main executable, not to library code. A Simulator bundle is
  signed ad hoc; a device or Mac bundle without an identity is left unsigned, and the build says
  so, as does `flui build macos` off a Mac and with `--universal`, which stage no bundle.
- **`flui-cli`**: `flui build ios|macos --dry-run` prints the signing plan: the profile's
  decoding, where nested code is looked for and the command each item is signed with, the
  commands for the bundle as staged, and the entitlements plist; it compiles nothing. With
  `--json` it is a `build.plan` event between `build.start` and a `build.done` with
  `"dry_run": true`. The `--json` artifact of an Apple bundle states `signing` as `signed`,
  `ad-hoc` or `unsigned`.
- **`flui-cli`**: `flui doctor --domains` checks the associated domains of the member `flui build`
  selects, taking its `--package` and `--example`, or of every workspace member, under a warning,
  when no one binary is selectable. The `apple-app-site-association` must name the application
  under the App ID prefix the build signs with: the provisioning profile's on a Mac, otherwise
  `[signing.apple] team`, with a note on each check that compares with the team.
