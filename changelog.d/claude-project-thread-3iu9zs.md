### Added

- **`flui-testing`**: `scenario::HeldPointer` holds one pointer across the steps of a test
  (`press`, `press_button`, `move_to`, `sweep`, `flick`, `release`, `release_button`, `cancel`,
  and `play` for a `Pointer` path), so a test reads what a press shows before it lifts. A stroke
  whose release speed a test reads is one step, `sweep` or `flick`, its points a frame apart.
  `Pointer::pen` and `Pointer::through` build a pen's path and a path through points.
- **`flui-testing`**: `Gesture::trackpad` plays a `gesture::Trackpad`: a pinch, a rotation and a
  pan (`pinch`, `pinch_in`, `rotate`, `pan`, `pan_in`, `hold`), on a tester with its agent and
  on one without.
- **`flui-testing`**: `Gesture::wheel` plays a `gesture::Wheel`, whose scrolls say what a device
  would: pixels or lines (`scroll`, `lines`), a wheel that turns in notches or scrolls
  continuously (`notched`, `precise`) and the phase of a scroll gesture, momentum included
  (`in_phase`).
- **`flui-testing`**: `Tester::semantics_action` and `Tester::set_value` (with their `try_`
  forms) ask an element for an action by name, as assistive technology does, with no pointer
  and no key.
- **`flui-testing`**: `Tester::audit` and `StillFrame::audit` judge the frame shown by the
  accessibility rules a test names and return the window's report. A finding, or a rule that
  did not run, is `TestError::AuditFailed` with the report.
- **`flui-protocol`**: protocol 0.40. A wheel's scroll action (`WheelAction::Scroll`) gains
  `precision` (`unknown` when absent) and `phase` (absent outside a scroll gesture), in the
  input recording's `ScrollPrecision` and `ScrollPhase`, which `flui_protocol::input`
  re-exports. The version is additive: an app that speaks 0.40 serves an older client, whose
  scrolls name neither field.

### Changed

- **`flui-runtime`**: `input.inject` plays a trackpad source, which it refused as
  `not_supported`: a pinch and a rotation reach the window as a pan-zoom of the cumulative
  scale and rotation, and a pan as a precise scroll with its phases, in a wheel's terms (a
  scrollable's offset grows by a positive delta). A trackpad step outside a gesture is
  `invalid_argument`.
  The scroll or trackpad gesture under way belongs to the agent's device in the window, which
  the window's input leases share (ADR-0410): a trackpad gesture begun, or the scroll gesture a
  wheel opens with a phase. The device carries one at a time, so a scroll or a trackpad step of
  another source is `invalid_argument` through whichever lease; a pointer's cancel takes the
  gesture back ahead of itself; `input.release` and the end of the lease whose source began it
  take it back as cancelled; and a host with no lease refuses a sequence that leaves one open
  (`LeftHeld`, which counts `gestures` beside `pointers` and `keys`).
- **`flui-protocol`**: `ReleasedInput` has the field `gestures`, the scroll or trackpad gestures a
  release took back, left out of the wire when it is zero.
- **`flui-protocol`**: `WheelAction::Scroll` and `PlannedInput::Scroll` have the fields
  `precision` and `phase`, which a struct literal now names.
- **`flui-driver`**: an OS lane refuses a scroll that names its precision or its phase
  (`os_scroll_precision`, `os_scroll_phase`), since the OS names both from the device it
  drives. The `android-input` scenario's touchpad row passes on the headless target.

### Fixed
- **`flui-runtime`**: an `input.inject` whose first tick fails after an earlier input of that
  tick reached the window answers the failure with a `partial` effect of no ticks, where it
  answered the failure alone, as if nothing had been sent. An input that is refused leaves the
  held state as it found it, so a source it named for the first time keeps no name and no
  pointer id. A release lets go the contact that went down last first, where it went by the
  order the sources were first named.
