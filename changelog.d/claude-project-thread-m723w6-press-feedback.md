### Added

- `PressFeedback` (`flui::widgets`): the sound and the haptic a platform's own controls answer a press with. Under the Android conventions a tap plays the system's click and a long press vibrates; under the iOS ones a long press plays the click with a heavy impact; elsewhere nothing plays. The click needs the `flui-system` plugin and follows the user's "touch sounds" setting.
- `InkWell::enable_feedback`: a well that gives its own feedback turns the platform's off.

### Changed

- Material's `InkWell`, and every control built on it, answers a tap and a long press with `PressFeedback`.
