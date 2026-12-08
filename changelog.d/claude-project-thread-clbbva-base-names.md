### Changed

- **`flui-foundation`**: ids have one name per operation. `Id`, `RawId` and `Identifier` construct with `new` and `try_new` and read with `get`; `zip`, `unzip`, `try_zip` and `new_checked` are renamed to them.
- **`flui-foundation`**: `RelativeRect::from_left_top_width_height` is renamed to `from_ltwh`, `Rect::union_pt` to `union_point`, `Matrix4::to_cols_array_f32` to `to_col_major_array_f32` and `InvalidMetrics` to `WindowMetricsError`.
- **`flui-scheduler`**: `UpdateScheduler::is_same_instance` is renamed to `ptr_eq`, std's name for the identity check, and `PostFrameHandle::targets_same_scheduler` to `targets`.
- **`flui-animation`**: `RunCanceled` is renamed to `RunCancelled` (its message reads "cancelled"), `AnimationRunFuture::is_canceled` to `is_cancelled` and `InvalidPlaybackRate` to `PlaybackRateError`.
- **`flui-interaction`**: `HapticCut` is renamed to `HapticsCut`, `HapticObserver` to `HapticsObserver` and `InvalidSamplingWindow` to `SamplingWindowError`.
- **`flui-interaction`, `flui-semantics`**: the callback aliases `KeyEventHandler`, `KeyCancelHandler`, `PointerRouteHandler`, `GlobalPointerHandler`, `SemanticsActionHandler` and `AssistiveFocusHandler` are renamed to the same names ending in `Callback`.
- **`flui-protocol`**: `NonFinite::of` is renamed to `classify`, `Outcome::of_failure` to `from_failure` and `MethodRow::of` to `for_method`.
- **`flui-system`**: `MalformedShare`, `MalformedGrant`, `MalformedRequest`, `MalformedTask`, `MalformedShortcut` and `MalformedAutostart` are renamed to `ShareRequestError`, `ParseGrantError`, `DialogRequestError`, `JumpListTaskError`, `ShortcutDefinitionError` and `AutostartRequestError`.

### Removed

- **`flui-foundation`**: `Id::new_checked` and the `zip` family are gone; `try_new` and `new` replace them.
