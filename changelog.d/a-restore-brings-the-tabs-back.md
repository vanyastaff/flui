### Added

- **`flui-widgets`**: an application reopens with the stacks of the tabs it did not show.
  `RouterHandle::save` reads the whole state of a Router as a `Restore`, which `Router::restore`
  takes. An application that writes it down reads its parts, `stack`, `run_starts` and `parked`, and
  puts them back with `Restore::start_run` and `Restore::park`, which answer a `RunStartError` or a
  `ParkedRunError` for what no longer fits; the rest of the restore stands (ADR-0443 §4).
