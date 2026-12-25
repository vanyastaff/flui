### Added

- **`flui-runtime`**: `RuntimeHostServices::with_owner_turn` lets any thread ask the host for a turn of the owner without a frame, `OwnerHost::runtimes_without_frames` and `next_background_wake` say what that turn serves and when, and `OwnerEffects::background` runs it.
- **`flui-scheduler`**: `FrameWaker::frames_enabled`.

### Changed

- **`flui-native`** (`testing`): a headless window that is covered, minimized or suspended is given no frame, and the one it asked for once it is seen again.
- **`flui-runtime`**: `OwnerHost::next_wake` leaves out the runtimes that run no frames.
- **`flui-scheduler`**: frames that are enabled again ask for a frame though one was asked for before.

### Fixed

- **`flui-app`**: timers, tasks, commands and posted work of an application go on while nobody sees its window: covered or minimized on Wayland and macOS, in a hidden browser tab, and on Android under a full-screen activity. They waited for a frame, which a window system does not give such a window ([ADR-0507](/docs/adr/ADR-0507-a-runtime-without-frames-is-served-by-the-owners-turn.md)).
