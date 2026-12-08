### Changed

- **`flui-scheduler`**: `FrameCompletionFuture` is `!Send`, like the `UpdateScheduler` whose
  `end_of_frame` returns it: its state is owner-thread state, an `Rc<RefCell<_>>`, and the future
  is polled on the owner thread
  ([ADR-0323](/docs/adr/ADR-0323-a-value-stays-on-the-owner-thread-unless-its-signature-names-what-crosses.md) §1).
