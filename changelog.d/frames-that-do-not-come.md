### Changed

- **`flui-scheduler`**: `FrameWaker::frames_run` replaces `FrameWaker::frames_enabled`: whether frames serve the UI runtime now, which is `false` too while its window system gives it none.
- **`flui-runtime`**: `OwnerHost::next_wake`, `next_background_wake` and `runtimes_without_frames` also answer for a runtime whose windows are given no frame though nothing says that nobody sees them: once its work has waited 100 ms for one, until one comes (`UiRuntime::frame_due`, `UiRuntime::owner_turn_due`).

### Added

- **`flui-scheduler`**: `UpdateScheduler::withhold_frames` and `frame_given` mark that the frames asked for do not come, and that one did; `UpdateScheduler::frames_run` says whether frames serve the UI runtime.
- **`flui-runtime`**: `RuntimeStatus::frames_run`; `UiRuntime::frame_due_for` and `OwnerHost::frame_due_for` say when a window is to be asked for a frame that serves a deadline of the host's own.
- **`flui-native`** (`testing`): `HeadlessHostWindow::simulate_frames_held` is a window system that gives a window no frame and says nothing of it.

### Fixed

- **`flui-app`**: a timer or a finished task no longer waits up to a second as a window is covered, minimized or restored on macOS, nor for a compositor's grace on a Wayland one that has no `suspended` state: work that has waited 100 ms for its frame is served without one ([ADR-0507](/docs/adr/ADR-0507-a-runtime-without-frames-is-served-by-the-owners-turn.md) §1).
