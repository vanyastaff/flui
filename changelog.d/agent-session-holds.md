### Added

- `session.holds` in the agent protocol (0.46): a connection asks what each of its window leases holds (contacts and keys down, a gesture under way, a clock rate, a perf span, recordings, subscriptions, the build status it set) and which subscriptions to the app's events it keeps, asked through each lease and answered at once, after every call sent before it, with `input_queued` naming input those calls still have to play; `flui_protocol::session::Holds`, `WindowHolds` and `WindowLease::holds` in `flui-view`.
