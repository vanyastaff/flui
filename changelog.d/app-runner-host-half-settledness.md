### Changed

- `flui-runtime`, `flui-app`: expose `ExecutionServices::in_flight`, `ExecutionServices::set_release_wake`, and `OwnerHost::{awaits_settled_answer, gather_unsettled, answer_settled}`, and compose the runner's host half of `UnsettledCauses` (`HostHalf::Complete`) in `flui-app` so `wait.settled` reports `SettleScope::Complete` and waits on in-flight background work, while unsatisfied `wait.until` calls end immediately with `WaitEnd::Idle` when an `AppRun` is at rest.
