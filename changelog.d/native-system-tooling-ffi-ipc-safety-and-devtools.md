### Fixed

- Fixed an out-of-bounds slice panic and HTML corruption in `flui-cli` `inject_reload_script` on non-UTF-8 bytes by searching raw bytes directly.
- Bounded the `flui-cli` agent IPC channels (`mpsc::sync_channel(256)`) to apply backpressure instead of growing memory without bound.
- Added null-pointer and buffer-length validation before `read_unaligned` in the Windows WinHTTP async status callback (`flui-native`).
- Added null-pointer checks on `FcFontSet::fonts`, `FcPattern`, and `FcCharSet` in Linux Fontconfig fallback discovery (`flui-native`).
- Guarded deferred accessibility adapter teardown in Apple `AdapterCell::with` with an RAII drop guard so panics do not leave detached adapters live (`flui-native`).
- Eliminated the TOCTOU metadata/open race in `FileStore::read` by opening with `O_NONBLOCK` on Unix and validating `file.metadata()` on the opened descriptor (`flui-native`).
- Cached `comctl32.dll` subclassing ordinals in a `OnceLock` and freed the module handle on ordinal lookup failure in `flui-system`.

### Changed

- Tracked `Ring::retained_frame_spans` incrementally in `flui-devtools` `Capture::publish` to avoid an `O(max_frames)` span-count sum under the ring mutex on every frame.
