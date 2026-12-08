### Changed

- **`flui-interaction`**: `GestureBinding::with_clock`, `GestureBinding::with_settings_and_clock`, `GestureArena::with_clock` and `GestureArena::binding_driven` take an `Rc<dyn MonotonicClock>` instead of an `Arc`. The binding, the arena, its observers and the haptics feedback live on the owner thread (ADR-0323 §1).
