### Added

- **`flui-driver`**: `Explore::at_larger_text` audits each different screen of an exploration once more with its text at
  another size, as a person has it who set that in the system. The size is a step (`Act::TextScale`), so the way to what
  breaks is shortened, replayed and written as a test like any other. `Window::set_text_scale` sets it by hand.
- **`flui check`**, **`flui drive explore`** and **`app.explore`** ask for twice the size: text that is cut, content that
  overflows, a control that is covered or out of reach, and a panic that only larger text brings on, are told with the
  steps to them.
- **`app.explore`** answers `unanswered`, the audits the app did not answer and why, and a defect its `text_scale`
  (protocol 0.109).

### Changed

- **`flui check`** and **`app.check`** tell a defect of a screen with its element and the shortest steps to it, as
  an exploration does, in place of the number of the step after which it first showed; `CheckedDefect` gives way to
  `ScreenDefect`. A defect is one rule in one wording whatever its measures, so a control seen at two sizes counts
  once. In `flui check --json` and a kept report they stand under `exploration`, as `defects` and `audits`, and
  `defect_kinds` is gone. A report `--save` kept before is not read by `--against`: save a new one.
- **`flui-driver`**: `Exploration::audits` is an `Audits`, which holds what `truncated` and `not_checked` did and counts
  the audits the app did not answer. `Sight::after` is `None` also once the exploration audited the screen.
