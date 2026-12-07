### Changed

- **`flui-foundation`**: ids have one name per operation. `Id`, `RawId` and `Identifier` construct with `new` and `try_new` and read with `get`; `zip`, `unzip`, `try_zip` and `new_checked` are renamed to them.
- **`flui-foundation`**: `RelativeRect::from_left_top_width_height` is renamed to `from_ltwh`, `Rect::union_pt` to `union_point`, `Matrix4::to_cols_array_f32` to `to_col_major_array_f32` and `InvalidMetrics` to `WindowMetricsError`.
- **`flui-scheduler`**: `UpdateScheduler::is_same_instance` and `PostFrameHandle::targets_same_scheduler` are renamed to `ptr_eq`.
- **`flui-animation`**: `RunCanceled` is renamed to `RunCancelled`, `AnimationRunFuture::is_canceled` to `is_cancelled` and `InvalidPlaybackRate` to `PlaybackRateError`.
- **`flui-interaction`**: `HapticCut` is renamed to `HapticsCut`, `HapticObserver` to `HapticsObserver` and `InvalidSamplingWindow` to `SamplingWindowError`.
- **`flui-interaction`, `flui-semantics`**: the callback aliases `KeyEventHandler`, `KeyCancelHandler`, `PointerRouteHandler`, `GlobalPointerHandler`, `SemanticsActionHandler` and `AssistiveFocusHandler` are renamed to the same names ending in `Callback`.
- **`flui-semantics`**: `SemanticsConfiguration::scopes_route`, `names_route`, `blocks_user_actions`, `blocks_previous_siblings` and `explicit_child_nodes` are renamed to `is_route_scope`, `is_route_name`, `is_blocking_user_actions`, `is_blocking_previous_siblings` and `has_explicit_child_nodes`, and `SemanticsNode::clips_children` to `is_clipping_children`.
- **`flui-protocol`**: `NonFinite::of` is renamed to `classify`, `Outcome::of_failure` to `from_failure` and `MethodRow::of` to `for_method`.
- **`flui-system`**: `MalformedShare`, `MalformedGrant`, `MalformedRequest`, `MalformedTask`, `MalformedShortcut` and `MalformedAutostart` are renamed to `ShareRequestError`, `ParseGrantError`, `FileDialogRequestError`, `JumpListTaskError`, `ShortcutDefinitionError` and `AutostartRequestError`.

### Removed

- **`flui-foundation`**: `Id::new_checked` and the `zip` family are gone; `try_new` and `new` replace them.
