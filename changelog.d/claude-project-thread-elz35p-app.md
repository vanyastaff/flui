### Changed

- `flui_app::WorkerHandle<I, O>`, `ServicePublisher<E>` and `ServiceEvents<E>` state `Send` on their type parameters, which their constructors already required.
