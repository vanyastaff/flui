### Changed

- What a removal leaves to destroy is destroyed in portions of 2 ms, the first at the end of the frame that removed it and the others in turns of the loop behind its input, so a click that hides thousands of rows shows its frame sooner (ADR-0541 §3). A tree never holds more than 65 536 of them. The headless hosts of `flui-testing` and `flui_app::testing` still destroy all of it in one pump.
- `WidgetsBinding::free_retired` and `PipelineCell::free_retired` answer how many values they destroyed. `retired_count` says how many wait.

### Added

- `UiRuntime::free_retired`, `has_retired` and `set_free_budget` with `FreeBudget` and `Freed`, `OwnerHost::runtimes_to_free` and `RuntimeOperation::FreeRetired`, for a host that runs its own loop.
- `HeadlessRunHandle::set_free_budget`, for a test of the portions.
