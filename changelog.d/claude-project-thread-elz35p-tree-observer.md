### Changed

- **`flui-view`**: `BuildOwner::set_tree_observer`, `BuildOwner::tree_observer` and `WidgetsBinding::install_tree_observer` take and return an `Rc<dyn TreeObserver>` instead of an `Arc`, and the factory `AppConfig::dev_tree_observer` returns one (`flui-app`). The observer is called on the owner thread alone (ADR-0323 §1).

### Added

- **`flui-foundation`**: `Arc<T>` is a `TreeObserver` for any `T: TreeObserver`, so an observer whose state another thread reads is installed as `Rc::new(Arc::clone(&state))`.
