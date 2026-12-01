### Changed

- **`flui-cli`**: between two builds of the development dylib, `flui run` builds the image of an
  edit to the library's sources without cargo (ADR-0394 §1). The image's build through cargo
  names `flui` its `RUSTC_WRAPPER`, which records the library's compile, and each edit runs that
  compile again: it saves the check of every unit of the image's graph that cargo makes before
  rustc starts, 0.7–0.8 s of a 3.0 s image build on Windows. A package with a build script, and a
  project that names a rustc wrapper of its own, build every image through cargo.
