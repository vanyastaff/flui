### Added

- `flui_protocol::method::Leaves`, `Change`, `Touch`, `Authority`, `Touching` and `Making`, with `Method::LEAVES`, `Method::NEEDS`, `Method::change` and `Method::repeats` and the `leaves` and `needs` fields of `MethodRow`: each row of the method table states what it leaves in a window and what a front end must have been granted to send it, and the schema (protocol 0.48) lists both for each method (ADR-0421 §3).
- `flui_driver::call_repeats`, whether a call named on the wire may be sent again when its answer did not arrive.

### Changed

- A timed-out `perf.start`, `recording.start` or `events.subscribe`, and their stops, are no longer retried: the runtime answers `may_have_run` with retry `never`, the driver, the in-process connection and `flui mcp`'s redial do not send them again, and a trace's generated test writes them. A timed-out build status is still sent again (ADR-0421 §4).
