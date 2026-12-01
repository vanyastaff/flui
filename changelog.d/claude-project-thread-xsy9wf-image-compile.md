### Added

- **`flui-cli`**: `flui run --json` reports each image it builds as `run.image {cargo}`, `false`
  when the image's recorded compile built it without cargo.

### Changed

- **`flui-cli`**: between two builds of the development dylib, `flui run` builds the image of an
  edit to the library's sources without cargo (ADR-0394 §1). The image's build through cargo
  names `flui` its `RUSTC_WRAPPER`, which records the library's compile, and each edit runs that
  compile again: it saves the check of every unit of the image's graph that cargo makes before
  rustc starts. On a Windows runner an edit's reload, from the save to its outcome, went from
  3.1–3.3 s to 1.7–1.8 s. A package with a build script, and a project that names a rustc wrapper
  of its own, build every image through cargo; a compile that cannot run, or that fails without
  reporting an error, builds that image through cargo.

### Fixed

- **`flui-cli`**: where a library's root is its package's (`path = "lib.rs"`), an edit of the
  manifest, the lock file or a configuration under `.cargo` builds the development dylib again
  and replaces the process, as one outside the library's sources does, instead of building only
  the image against the dylib of the manifest as it was.
