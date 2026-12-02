### Changed

- A `Notifier` (and so a `ChangeNotifier`, a `FocusNode` and every controller built on one)
  allocates its listener storage with its first listener, clone or minted id, not at creation:
  a channel nobody listens to costs no allocation. `Notifier::new` is a `const fn`.
