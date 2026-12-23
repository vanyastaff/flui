### Added

- **`flui-protocol`**: an app's hello names its run. `HelloReply` carries `epoch`, an `Epoch` the app draws as it starts, and `run_tag`, a `RunTag` that `flui run` counts from `1` for each process it starts and hands over in `FLUI_AGENT_RUN_TAG`, or `flui.agent.run_tag` for a page and an Android app. A request may carry the `epoch` its handles came with (`Request::in_run`), and an app that has restarted since refuses it `stale` before it looks at anything else, where a kept handle would have named another element ([ADR-0421](/docs/adr/ADR-0421-a-windows-runtime-owns-every-hold-a-development-client-leaves.md)).

### Changed

- **`flui-protocol`**: protocol 0.56. `HelloReply::new` takes the run's epoch and tag, and an app and a client on either side of this version refuse each other. The numbers of recordings and subscriptions are `RecordingNumber` and `SubscriptionNumber`, so one kind cannot be passed for the other. They are still written as numbers, from 1 to 2^32 - 1: one outside that is refused `invalid_argument`, where it was `unknown_handle`.
- **`flui-runtime`**: `ServiceConfig` takes the run's `epoch` and `run_tag`, and a subscription to the app's own events keeps its number for the app's life: before, each connection counted its own from `1`.
- **`flui-app`**: an app started with a run tag that does not read, or with no source of random numbers, serves no driver agent and logs why.
