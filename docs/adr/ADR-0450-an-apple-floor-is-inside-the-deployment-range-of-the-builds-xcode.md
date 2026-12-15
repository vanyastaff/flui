# ADR-0450: An Apple floor is inside the deployment range Apple lists for the Xcode FLUI builds with

- **Status:** Proposed (2026-12-15)
- **Date:** 2026-12-15
- **Supersedes in part:** [ADR-0244](ADR-0244-os-version-floors-and-gates.md) decision 1's list of
  inputs for macOS and iOS only: the deployment range of the build's Xcode joins the Rust target,
  the GPU backend and the APIs the backend cannot work without. Unchanged: every other
  environment's floor, the gates of decision 4, the refusal of decision 3 and the triggers of
  decision 9, under which a change of Xcode is a dependency that drops a version.
- **Related:** [ADR-0255](ADR-0255-mobile-and-web-hosts.md) (the iOS host, whose APIs the floor
  decides), [ADR-0375](ADR-0375-before-the-first-release-a-pull-request-runs-a-fixed-gate-and-no-api-contract-gate.md) (the
  nightly jobs that build for Apple systems)
- **Sources:** Apple, "Xcode: SDKs and system requirements",
  <https://developer.apple.com/support/xcode/>; Apple, "Upcoming requirements",
  <https://developer.apple.com/app-store/submissions/>; Apple Developer Forums threads
  [821370](https://developer.apple.com/forums/thread/821370) and
  [805506](https://developer.apple.com/forums/thread/805506); Flutter, "Supported deployment
  platforms", <https://docs.flutter.dev/reference/supported-platforms>; each read on 2026-12-15

## Context and problem statement

ADR-0244 §1 sets a floor to the highest of three minimums: the Rust target's, the enabled GPU
backend's and those of the APIs the backend cannot work without. On Apple systems that gave iOS
13.0 and macOS 10.13 on x86_64, 11.0 on arm64. A fourth party decides what an Apple build can do,
and the three inputs do not name it: the Xcode whose linker and SDK rustc links with, which also
uploads, simulates and debugs the application. What bears on it:

| Fact | Evidence |
|---|---|
| Apple lists three ranges for each Xcode. "Deployment Targets" is "the OS range supported by this version of Xcode for uploading apps to App Store Connect"; "Device Support" is the range for "installing and debugging applications on device"; "Simulator" is the range its Simulator runs | Xcode page (Sources) |
| Xcode 26.6: deployment targets iOS 15 to 26.5 and macOS 11 to 26.5; device support and Simulator from iOS 15. Xcode 27.3: deployment targets iOS 15 to 27 and macOS 12 to 27; device support and Simulator from iOS 17 | the same page |
| Apple names that range as the store's requirement: "Distribution through the App Store requires a minimum deployment target of iOS 15. For future reference, you can find this information listed on the Xcode Support webpage." | an Apple DTS engineer, forum thread 821370 |
| Below the range a build still links, and uploads of it have been taken: Xcode 26 accepts a hand-entered iOS target from 12.0. Applications built that way for iOS 12 began to crash at launch after a change on Apple's side in March 2026, until Apple repaired it | forum threads 805506 and 821370 |
| From April 2027 App Store Connect takes an iOS build only from the iOS 27 SDK with a target of iOS 15 or later; the list names no macOS rule | "Upcoming requirements" (Sources) |
| The nightly jobs build for macOS and iOS on `macos-latest`, whose image, `macos-26-arm64`, has Xcode 26.6 as its default | `.github/workflows/nightly-platforms.yml` |
| No FLUI build has run on iOS 13 or 14 or on macOS 10.13 to 10.15, so the gates and selector probes written for them never took their lower path on a system | `docs/gaps.md`, "Version floors and the GPU fallback not run on devices" |
| Every iPhone and iPad that runs iOS 13 or 14 can install iOS 15. The Macs that stop at macOS 10.13 to 10.15 are Intel models older than the list for macOS 11, which starts at the MacBook Air of 2013, the MacBook Pro of late 2013 and the iMac and Mac mini of 2014 | Apple Support, "iOS 15 and iPadOS 15 are compatible with these devices" and its list of the computers macOS 11 is compatible with |
| Flutter 3.50 supports iOS 15 to 27 and macOS 12 to 27 | Flutter's page (Sources) |

Which releases may an Apple floor name, when the toolchain that links, uploads, simulates and
debugs the application supports only a range of them?

## Decision drivers

- The floor is the lowest version the stack can run on, never a market-share choice (ADR-0244
  §1): a release is dropped only for a cause in the stack.
- A floor is a release an application can ship at, through the stores, with the toolchain FLUI
  builds with.
- A floor is run before it is claimed (ADR-0244 §8), and a defect found there has to be
  reproduced under a debugger.
- One rule for both Apple systems and both architectures, read from a source a reader can open.
- The floor moves when FLUI changes something on purpose, never when a date passes.

## Considered options

1. The three inputs of ADR-0244 §1 alone: iOS 13.0; macOS 10.13 on x86_64 and 11.0 on arm64.
2. Also the first release of the "Deployment Targets" range Apple lists for the Xcode FLUI builds
   with.
3. Also the first release that Xcode can simulate or install on ("Simulator", "Device Support").
4. Two floors per Apple system: option 2 for a store build, option 1 for a macOS build delivered
   outside the Mac App Store.
5. Option 2 read for the newest released Xcode, whatever the builds use.

## Decision

Chosen option: 2, because the range is the one Apple supports for delivery, so a floor inside it
is a release an application can ship at and Apple keeps working, and because it is one published
row that gives both systems and both architectures their floor.

### §1. The deployment range of the build's Xcode is an input to an Apple floor

On macOS and iOS a floor is the highest of the three minimums of ADR-0244 §1 and the first
release of the "Deployment Targets" range Apple lists for the Xcode FLUI builds with.
`platform-support.toml` states that Xcode once, by major release, and each Apple floor's `set-by`
names it:

```toml
[apple]
xcode = 26

[macos]
version = "11.0"
set-by = "the deployment range Apple lists for Xcode 26, which starts at macOS 11; …"

[ios]
version = "15.0"
set-by = "the deployment range Apple lists for Xcode 26, which starts at iOS 15, …"
```

With Xcode 26 the floors are iOS 15.0 and macOS 11.0, on x86_64 and arm64 alike.

### §2. The floors move in the change that moves the build's Xcode

A change of `[apple] xcode` reads the new release's row of Apple's table and restates both
floors, deleting the gates ADR-0244 §4 then rejects. It is the first trigger of ADR-0244 §9: a
dependency drops a version. Xcode 27 lists macOS 12 and iOS 15. No floor moves while `xcode`
stays, whatever Apple releases.

### §3. The Simulator and device ranges set no floor

A floor release the build's Xcode cannot simulate or install on stays supported. Its run for
ADR-0244 §8 is made on a device that installs the signed build without Xcode, and until then its
"Version floor" row of `crates/flui-native/platform-parity.toml` claims no run. With Xcode 27
that is iOS 15 and 16.

### Consequences

- Good, because every Apple floor is a release Apple takes an upload for, and with Xcode 26 one
  the Simulator runs and Xcode debugs.
- Good, because macOS has one floor: the per-architecture pair and the gates and selector
  probes for the dropped releases, which no run ever reached, are gone.
- Good, because the reach matches Flutter 3.50's on iOS and is one release wider on macOS.
- Bad, because Intel Macs that stop at macOS 10.13 to 10.15 are refused, which a build delivered
  outside the Mac App Store could still have reached.
- Bad, because the macOS floor follows Apple's yearly range: the move to Xcode 27 raises it to 12.
- Neutral, because no iPhone or iPad is lost: each device on iOS 13 or 14 can install iOS 15.

### Confirmation

- `a_malformed_root_file_is_refused` (`flui-cli`, module `platform_floor`): a `[apple] xcode` that
  the `set-by` of the macOS or the iOS floor does not name is refused, so the stated Xcode and the
  stated reasons cannot part.
- The nightly `ios` job's step "The floors' Xcode is this runner's" fails when the runner's
  `xcodebuild -version` is another major release than `[apple] xcode`, so a runner image that
  moves cannot leave the floors read for the old one.
- A gate at or under a floor does not compile (ADR-0244 §4), which the nightly and main's
  type-check of each Apple target hold.
- That a floor is the first release of Apple's row for that Xcode is read from the page by the
  change that edits `xcode`; the page is this record's first source.

## Pros and cons of the options

### 1. The three inputs alone

- Good, because it names the lowest releases a binary can be linked for.
- Bad, because the floors sit below the range Apple supports for delivery, where a build is
  accepted at Apple's discretion and has broken without notice (thread 821370).
- Bad, because with Xcode 26 iOS 13 and 14 have no Simulator and no device support, so neither
  the proof of ADR-0244 §8 nor a debugger reaches them.
- Bad, because the gates and probes for those releases are code no run executes.

### 2. The deployment range of the build's Xcode

- Good, because Apple states it as the store's requirement and publishes it per Xcode.
- Good, because it moves only with `[apple] xcode`, a value FLUI edits.
- Bad, because it gives up releases a binary could still be linked for.

### 3. The Simulator and device ranges

- Good, because every floor could run in CI's Simulator.
- Bad, because macOS has no such range, so the two systems would follow different rules.
- Bad, because Xcode 27 starts both at iOS 17 while Apple still takes uploads for iOS 15: two
  releases dropped for the convenience of the proof.

### 4. A store floor and a direct floor

- Good, because a notarised macOS build outside the store keeps the older Intel Macs.
- Bad, because `flui build` would need the delivery channel to pick a floor, the per-architecture
  pair and its gates stay, and the lower floor stays unproven.

### 5. The newest Xcode's range

- Good, because the floor never lags Apple's table.
- Bad, because a floor would rise on Apple's release day with no change in FLUI's builds, ahead
  of the toolchain that has to prove it.

## More information

The versions each floor unlocks are in the generated [version map](../version-map.md). The reads
still made the way a lower floor needed are listed in
[`docs/gaps.md`](../gaps.md#version-floors-and-the-gpu-fallback-not-run-on-devices).
