### Added

- `perf.stop` reports `input_to_present`: each input's latency from its routing to the showing of the frame that carried it, as the platform reported the showing, in INP's phases (input delay, processing, presentation delay). A window whose host reports no presentation reports none, and a showing stamped before its frame's submit counts no input.
- `FrameSnapshot::shown_at`, `FrameSnapshot::shown_latencies` and `FrameClock::record_shown`: the time the platform showed a frame, kept on that frame's snapshot.
- `flui_protocol::perf::Latency::new`.
