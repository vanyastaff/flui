### Changed

- What a removal leaves to destroy is destroyed in portions of 2 ms, the first at the end of the frame that removed it and the others in turns of the loop behind its input, so a click that hides thousands of rows shows its frame sooner (ADR-0541 §3). An operation that ends leaves no more than 65 536 of them waiting in a tree. The headless hosts of `flui-testing` and `flui_app::testing` still destroy all of it in one pump.
- `WidgetsBinding::free_retired` and `PipelineCell::free_retired` answer how many values they destroyed. `retired_count` says how many wait, `None` for a `WidgetsBinding` that is borrowed.

### Added

- `UiRuntime::free_retired`, `has_retired` and `set_free_budget` with `FreeBudget` and `FreeingProgress`, `OwnerHost::runtimes_to_free`, `OwnerHost::drives_now` and `RuntimeOperation::FreeRetired`, for a host that runs its own loop.
- `HeadlessRun::start_freeing`, for a test of the portions.

### Fixed

- `RetiredStack::end_pass` takes a mark of an earlier pass and moves nothing of that pass, where it panicked.
- `PipelineCell::free_retired` frees nothing while its owner is borrowed further up the stack, where a destructor that came back to the owner panicked.
