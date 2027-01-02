### Changed

- `flui-runtime`, `flui-app`: expose `ExecutionServices::in_flight` and `OwnerHost::{awaits_settled_answer, gather_unsettled, answer_settled}`, and compose the runner's host half of `UnsettledCauses` (`HostHalf::Complete`) in `flui-app` so `wait.settled` reports `SettleScope::Complete`, waits on in-flight background work, and ends immediately with `WaitEnd::Idle` when an `AppRun` is at rest.
