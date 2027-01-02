### Changed

- `flui-engine`, `flui-runtime`, `flui-app`: count evicted `FrameTiming` entries when a slot's 16-entry timing inbox overflows (`RasterSender::drain_timings_with_dropped`, `FrameSink::take_frame_timings` -> `u64`, reported in `perf.read`'s `dropped`), and wire `RuntimeHostServices::with_time_line_sink` so `perf.start`, `perf.read`, and `perf.stop` sync `SlotChange::TimeLine` and drain ready frame timings immediately without waiting for another submit.
