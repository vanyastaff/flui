### Added

- **`flui-protocol`**: an act answers `effect: declined` (`EffectKind::Declined`) when the element was asked and did not
  do it: its action is off, had nowhere left to go or was gone by then. It read as `ran`, so an agent went on as if it
  were done. Protocol 0.74, which refuses older clients: they read no effect they do not know.
- **`flui-protocol`**: a text criterion of a locator or a wait is read from a bare string too, `{"name": "Save"}`, which is
  the whole text; it is written in full as before.
- **`flui-driver`**: `Error::Declined`: `tap`, `command`, `scroll_into_view` and the other acts of an element fail where
  the app was asked and did not do it, and a test generated from a trace checks it.
- **`flui-testing`**: `TestError::Declined`: an act of the `Tester` on an element fails where the element did not do it.

### Changed

- **`flui-semantics`** (breaking): `SemanticsActionHandler` is a type made by `SemanticsActionHandler::new` and answers an
  `ActionOutcome`; a closure that returns nothing did it. `SemanticsActionInvocation::invoke` answers it. `ActionOutcome`
  moved here from `flui-widgets`, which exports it still, and is no longer `#[non_exhaustive]`.
- **`flui-widgets`**: a handler of `Semantics` and the closure of a `CallbackAction` may answer an `ActionOutcome`. A
  `CallbackAction` that answers `NotPerformed` leaves its key unconsumed, for the platform. A scroll, a slider and an
  anchored drag at their end, a pan that moves nothing and a control that has gone answer it to assistive technology and
  to an agent.
- **`flui-widgets`**: a semantics step on a `PageView`, or on any scrollable that snaps, goes to the next target even where the step
  is too short to leave the one it stands on; it sprang back.
- **`flui-widgets`**: a scrollable in motion that is asked for the offset it passes stops there.
- **`flui-widgets`**: an increment of a `Slider` that stands at the end of its range no longer calls `on_changed`.
- **`flui-view`** (breaking): the `EventOutcome` of a `Result` takes that of its `Ok` value, which has to implement it; a write that
  answers a `bool` (`set_if_changed`) did what it was asked either way.
- **`flui-testing`** (breaking): `invoke_semantics_action` answers the `ActionOutcome`.
