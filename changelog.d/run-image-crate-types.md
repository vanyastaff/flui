### Fixed

- `flui run` on Linux and macOS reloads an application whose library names its crate types (`crate-type = ["rlib"]`, `["dylib"]`, or `["lib", "cdylib"]`) as an image, instead of taking it for one without a library and restarting the process; one with no library such an image can stand for says why it restarts.
