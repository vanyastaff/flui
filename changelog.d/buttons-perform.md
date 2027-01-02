### Added

- **`flui-widgets`, `flui-material`, `flui-cupertino`**: a button performs an intent in place of a callback:
  `FilledButton::new(Text::new("Add")).performs(AddToBasket { count: 1, .. })`. It is enabled while the action above it is
  and follows it by itself, and an agent that presses it may set the fields the intent opens. `RawButton`, the Material
  buttons, `FloatingActionButton`, `BackButton`, `Chip` and `CupertinoButton` have it; `flui_widgets::Press` gives it to a
  control of your own ([ADR-0526](/docs/adr/ADR-0526-an-agent-does-an-operation-with-some-fields-of-its-intent-set-otherwise.md)).
- **`flui-widgets`**: `Semantics::on_click_with` offers a click with arguments.
- **`flui-driver`, `flui-testing`**: `semantics_action_with` gives arguments to a press. An exploration tries every operation
  with arguments at the ends of what each takes, between them and with a text that is not ASCII, and its failure names the
  argument and the value: `FoundDefect::given`. `Exploration::refused` lists the operations the app refused with all of them.
- **`flui-protocol`**: `app.explore` reports them as `refused`; the protocol is 0.78.

### Changed

- **`flui-semantics`**: BREAKING: `ActionCall::Click` carries the arguments of the call; `ActionCall::click()` gives none.
- **`flui-driver`**: BREAKING: `explore::Gesture::Command` is `{ label, given }`, with the samples of its arguments, and
  `Gesture::Action { action, given }` is new.

### Removed

- **`flui-material`, `flui-cupertino`**: BREAKING: `FloatingActionButtonState` and `CupertinoButton::enabled`:
  `FloatingActionButton` is a stateless view, and a button is enabled as its press can be done.
