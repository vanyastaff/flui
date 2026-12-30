### Changed

- **`flui-interaction`**: `GestureBinding::set_sample_period(Duration)` and `sample_period()` replace
  `set_sampling_clock` and `sampling_clock`, and `SamplingClock` is gone: its `Fixed` and `Manual`
  variants gave the binding the same period and nothing else.

### Removed

- **`flui-interaction`**: public methods nothing called: `HitTestResult::dispatch_pan_zoom`,
  `GestureArena::has_eager_winner` and `Velocity::distance_over_duration`. The steps by which a hit
  path is walked and a gesture setting is read inside the crate (`entries_with_scroll_targets`,
  `entries_with_pan_zoom_targets`, `InteractionDispatchHandle::invoke_smart_zoom_target`,
  `EventPropagation::should_stop`, `GestureSettings::exceeds_double_tap_slop` and others) are no
  longer public.
