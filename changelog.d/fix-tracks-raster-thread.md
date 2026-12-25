### Fixed

- The raster thread's timed wait in `flui-engine` finishes sub-tick deadlines on Windows through high-resolution sleep slices instead of `WaitOnAddress`'s ~15.6 ms system clock quantum, keeping 120 Hz (8.33 ms) autonomous track pacing within target while the UI thread is blocked.
