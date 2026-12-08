### Changed

- **`flui-view`**: `BuildOwner::set_tree_observer`, `BuildOwner::tree_observer` and `WidgetsBinding::install_tree_observer` take and return an `Rc<dyn TreeObserver>` instead of an `Arc`, and the factory of `flui-app`'s `AppConfig::dev_tree_observer` returns one. The observer is called on the owner thread alone (ADR-0323 §1).
- **`flui-devtools`**: `InspectorCounters` is a handle whose clones share one set of counters. A factory hands each runtime `Rc::new(counters.clone())` and the application reads `snapshot()` through its own clone, on any thread.
