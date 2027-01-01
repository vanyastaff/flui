### Changed

- Scale pointer resampling lookback with display frame period via `flui_interaction::pointer::resample_lookback_for` (38 ms at 60 Hz, ~21.7 ms at 120 Hz, ~13.3 ms at 240 Hz), reducing resampled input-to-photon latency by 16-25 ms on high-refresh displays.
- Skip redundant full-tree hit testing and `MouseTracker::resolve_motion` in `GestureBinding` when hover is already frozen.
