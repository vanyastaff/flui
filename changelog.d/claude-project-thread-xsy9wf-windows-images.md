### Added

- `flui run` builds images on Windows under `FLUI_RUN_IMAGES=1`: the application's library reloads as an image with each `State` kept, as on Linux and macOS. It is off by default there until the image reload is shown at least 30% shorter than the static build (ADR-0096 §2).
- On Windows `flui run` counts the development dylib's exports and reports them as `run.dylib {exports}`. A dylib past 55,000 exports there, one whose exports cannot be read, or one that fails to build on any host runs the static build with a process restart until the dependencies change, since no edit of the application fixes it.

### Fixed

- An image session starts its launcher from a copy staged beside a copy of the development dylib, so a rebuild never writes a file the running process has mapped, and an image build finds the dylib's crates through one search path, which keeps its command line within Windows' limit.
