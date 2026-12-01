### Added

- **`flui-cli`**: `flui run --json` reports each image it builds as `run.image {cargo}`, `false`
  when the image's recorded compile built it without cargo.

### Changed

- **`flui-cli`**: between two builds of the development dylib, `flui run` builds the image of an
  edit to the library's sources without cargo (ADR-0394 §1). The image's build through cargo
  names `flui` its `RUSTC_WRAPPER`, which records the library's compile, and each edit runs that
  compile again: it saves the check of every unit of the image's graph that cargo makes before
  rustc starts. On a Windows runner an edit's reload, from the save to its outcome, went from
  28–37% to 42–52% shorter than the static build's of the same run. A package with a build
  script, and a project that names a rustc wrapper of its own, build every image through cargo;
  a compile that cannot run, or that fails without reporting an error, and an edit of a crate
  whose manifest sits below the package's, build that image through cargo. The record of the
  compile, which holds the build's environment, is readable by its owner alone.
- **`flui-cli`**: an image session watches the package's build script and the `.cargo`
  configurations of the package and the workspace beside its manifests and lock file.

### Fixed

- **`flui-cli`**: an edit of a file cargo reads for the package (its manifest, the lock file or
  the build script beside it, a configuration under `.cargo`) builds the development dylib again
  and replaces the process wherever the library's root is, `src` or the package's own
  (`path = "lib.rs"`), instead of building only the image against the dylib of the files as they
  were.
