### Added

- `flui_engine::RasterExecutor::spawn` starts the executor on its own raster thread and answers
  an `ExecutorHandle` with the sender: a send wakes the thread, a slot holds two settlements
  undrained, and `ExecutorHandle::detach` and `shutdown` wait as long as the thread gets something
  done every `WEDGED_AFTER`. A thread that does not is `ExecutorHealth::Died`, and
  `RasterSender::take_executor_failure` answers why (`ExecutorFailure::Wedged`), as does a
  contained panic of a turn (`ExecutorFailure::TurnPanicked`).
- `flui_engine::testing::ScriptedSlots` can be handed to a raster thread, and
  `ScriptedSlots::hold_next_render` stands for a render that does not answer.
