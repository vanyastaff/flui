### Added

- **`FrameFailureCallbackFactory`** (`flui-runtime`, re-exported by `flui-app`): a `Send + Sync`
  factory that builds one `FrameFailureCallback` for each runtime it is installed on.

### Changed

- **`FrameFailureCallback` is owner-local** (`flui-runtime`): `FrameFailureCallback::new` no longer
  needs `Send + Sync`, so a handler may capture an `Rc`; it is called only on its runtime's owner
  thread.
- **`AppConfig::with_frame_failure_handler` takes a `FrameFailureCallbackFactory`** (`flui-app`),
  and `AppConfig::frame_failure_handler` holds one. Each window's runtime now gets a fresh handler
  from the factory instead of every window sharing one handler, so state a handler captures by
  value (a counter, an escalation policy) is per window. To see every window's failures
  together, share that state from the factory, for example through an `Arc<Mutex<…>>` each
  handler clones.
