# Async

A view shows the result of async work with `FutureBuilder` (one answer) or `StreamBuilder` (a
sequence of answers). Both are in `flui::widgets` and its prelude, and both build from an
`AsyncSnapshot`: its `ConnectionState` says whether the work is waiting or done, and it holds
either the data or the error.

- **Loading and error states.** `build` matches the snapshot: a progress indicator while it
  waits, the data when it is done, an error view with a Retry button when it failed.
- **Retry.** A `FutureBuilder` carries a key beside the factory that makes its future, and
  subscribes again exactly when the key changes. A Retry button bumps a `Signal` that the key is
  built from; the future is never created inside `build`.
- **Cancellation.** When the builder leaves the tree (a route is popped mid-fetch), its task is
  cancelled and the completion never schedules a rebuild.

The future runs on the UI thread's async driver, so it may hold `Rc` state. Work that blocks or
computes for long goes to a worker lane through `flui::app::TaskSpawner`: `spawn_io` for an
await-heavy future, `spawn_compute` for CPU work, each with a `CancellationSignal` and a
`TaskOutcome` that reports a cancel or a contained panic.

The source and its tests:
[`future_builder.rs`](https://github.com/vanyastaff/flui/blob/main/crates/flui-view/src/element/future_builder.rs),
[`stream_builder.rs`](https://github.com/vanyastaff/flui/blob/main/crates/flui-view/src/element/stream_builder.rs),
and the worker lanes in
[`lifecycle.rs`](https://github.com/vanyastaff/flui/blob/main/crates/flui-app/src/app/lifecycle.rs).
