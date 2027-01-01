### Changed

- A presentation's animation registry is driven through `flui_animation::__runtime::AnimationRegistryDriver`, which owns the root registry and alone ticks it (`tick_all`, `tick_all_with_recovery`), binds it (`set_frame_requester`, `set_build_phase`) and closes it (`prepare_close`, returning `AnimationRegistryRetirement`) (ADR-0382). The `AnimationRegistry` handle a tree receives keeps registration, nesting, muting and its read-only queries. Migration: a test that ticked a registry it created declares `let driver = AnimationRegistryDriver::new();`, registers on `driver.animation_registry()` and ticks `driver`.

### Removed

- `AnimationRegistry::tick_all`, `AnimationRegistry::tick_all_with_recovery`, `AnimationRegistry::set_frame_requester`, `AnimationRegistry::set_build_phase` and `AnimationRegistry::prepare_close`; `AnimationRegistryRetirement` left the crate root for `flui_animation::__runtime`. `flui_sdk::animation` and `flui::animation` no longer reach the frame driver's seam.
