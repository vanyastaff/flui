### Added

- **`flui-driver`, `flui-testing`**: `type_text_with(text, TypeMode::Insert)` commits text at the caret; `type_text` now replaces what the field holds.
- **`flui-protocol`**: `element.type_text` takes a `mode` (`replace`, the default, or `insert`), the answer of an act that typed names the field's `value` after it, and `not_actionable` names `focused` when the keyboard focus never reached the target and `editable` when nothing there takes text (protocol 0.57).
- **`flui-protocol`**: `element.actionability` answers `focus` and `editable` beside the checks of a pointer's act: where the keyboard focus is, seen from the element (`within` it, `around` it, `elsewhere`, or nothing while a move of it is not drawn yet), and whether what holds it takes text.
- **`flui-interaction`**: `FocusManager::transitions` counts the moves of the primary focus, one to nothing included.
- **`flui-semantics`**: `SemanticsOwner::focus_against` answers where the focus stands against an element and `SemanticsOwner::focused_element` which element holds it.

### Changed

- **`flui-protocol`**: `element.type_text` puts its text in place of all the field holds, so the call made twice leaves the field as the call made once does; an empty text clears it. The app speaks 0.57 only to clients of 0.57 and later.
- **`flui-protocol`**: `element.press_keys` gives its target the focus by the target's own focus action, and leaves a target that has the focus as it is, where it tapped the target and so pressed a button that `Enter` was about to press. An element that offers no focus is refused, never tapped.

### Fixed

- **`flui-runtime`, `flui-driver`**: `element.type_text` and `element.press_keys` sent their input right after the tap that focuses, whether or not the focus arrived, so the text could go to another field or nowhere and the call answered as if it had been typed. On every path they now wait until the window's tree shows the focus on their target and refuse the call when it does not come, under `force` too; calls made together each type into their own target. A call at a point types only where the focus went as its own tap played with nothing else coming to the window, or on the element a pointer there reaches; the driver, where it plays the input itself, checks a point only with an app that serves `element.locate`.
- **`flui-runtime`**: `element.perform_action` in a window that draws no frame, hidden or covered, was answered only when the caller's own timeout ended; it answers in a frame's time, or in a second when the window was hidden after the action ran, with `readback_failed` set.
- **`flui-driver`**: a call that waits for an element's state over a headless app, whose frames the call itself asks for, ends at its deadline. It asked for the same frame for ever when that frame was presented before any time passed.
