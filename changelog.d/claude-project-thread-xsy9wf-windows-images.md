### Added

- `flui run` builds images on Windows, as on Linux and macOS: the application's library reloads as an image with each `State` kept. An edit of the library's sources reloads 42–52% sooner than under the static build (ADR-0096 §2), and 28–37% sooner where every image builds through cargo (a package with a build script, an author's rustc wrapper). `FLUI_RUN_IMAGES=0` runs the static build with a process restart on any desktop.
- On Windows `flui run` counts the development dylib's exports and reports them as `run.dylib {exports}`. A dylib past 55,000 exports there, one whose exports cannot be read, or one that fails to build on any host runs the static build with a process restart until the dependencies change, since no edit of the application fixes it.

### Fixed

- An image session starts its launcher from a copy staged beside a copy of the development dylib, so a rebuild never writes a file the running process has mapped, and an image build finds the dylib's crates through one search path, which keeps its command line within Windows' limit.
