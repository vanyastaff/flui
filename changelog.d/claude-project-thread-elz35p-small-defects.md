### Changed

- **`flui-rendering`**: `PipelineOwner::scene_applied` answers an `AppliedScene`, whose `announce` the
  host calls once it holds no borrow of the pipeline: it tells the leader watches of the new scene and
  drops the version replaced.

### Fixed

- **`flui-view`**: `WidgetsBinding::schedule_root_rebuild` rebuilds the rows a lazy list has built, and
  a tree observer attached to a running application is told of them. Both stopped at the list.
- **`flui-rendering`**: a leader watch made by a `tracing` subscriber or the frame-scheduled hook while a
  frame tells of a moved leader starts from the scene just applied, not from the one before.
- **`flui-rendering`**: a change inside a subtree its parent does not paint (a page another covers, a
  group at an opacity of zero) no longer logs the warning `dirty node not reached by root descent`.
