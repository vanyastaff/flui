### Fixed

- Bounded consecutive same-route pops in `NavigatorHandle::pop_until` so a route whose `did_pop` keeps returning `false` cannot spin indefinitely while still draining finite local-history entries (`flui-widgets`).
- Rejected empty `Routable::back_stack` results in `RouterHandle::go_within` and `Router::from_location`, checked `self.mounted()?` after `dismiss_popups` in `RouterHandle::replace`, and bounded nested `on_unknown` redirect depth in `RouterUrlOwner::unknown` (`flui-widgets`).
- Rejected `"//"` and `"//?..."` as malformed empty-segment paths in `RoutePath::parse` (`flui-view`).
- Replaced unchecked `Instant + Duration` deadline arithmetic with `checked_add` across `BackgroundPace::defer`, `FallbackWake::{arm_after_no_present, next_wake}`, `FirstReveal::after_frame`, and `DemandGovernor::observe` (`flui-app`, `flui-runtime`).

### Changed

- Streamed `Matcher::query_repeated` directly into `Option<Vec<T>>` without allocating an intermediate `Vec<Cow<str>>` (`flui-widgets`).
