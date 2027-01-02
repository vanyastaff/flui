### Changed

- **`flui-app`**: a finger is drawn where it was 5 ms before the frame, whatever the rates of the
  touch screen and the display, so a list no longer shakes under a finger that moves evenly
  ([ADR-0648](/docs/adr/ADR-0648-a-finger-is-drawn-where-it-was-five-milliseconds-before-the-frame.md)).
  It is the default of an application; `AppConfig::pointer_resampling(PointerResampling::Disabled)`
  turns it off. Recognition and velocity read every reading as it was measured and when it arrives.
- **`flui-interaction`**: a drag, multi-drag, tap-and-drag or scale update can come in a frame with no
  new reading; its global delta is zero then. The delta of a drag along one axis never goes against the
  finger, so a list dragged to its end stays there when the finger stops. A recognizer of your own gets such frames where
  `GestureRecognizer::follows_frames` answers `true`, and reads
  `PointerMove::frame_position` and `PointerMove::is_repeat`.
- **`flui-widgets`**: a scrollbar's thumb dragged past the end of its track stays at the end until the
  finger is back at it; before, it left the end as soon as the finger turned.

### Removed

- **`flui-interaction`**: `PointerEventResampler`, `resample_lookback_for`,
  `DEFAULT_RESAMPLE_LOOKBACK`, `DEFAULT_SAMPLE_PERIOD`, `GestureBinding::set_sample_period` and
  `sample_period`, `InvalidSamplingWindow`. Use `ContactPath`, which answers where a finger is at a
  moment; `GestureBinding::flush_pending_moves_at` takes the time of the frame alone.
