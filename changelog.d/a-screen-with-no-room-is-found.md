### Added

- **`flui-protocol`**: three rules of a screen's layout, each a value of `AuditRule`. `content_overflow`: a row, a
  column, a wrap, a grid, a table or an overflow bar holds content past its edge, or a text is painted past its box. `text_cut`: lines of
  a text are clipped or left out and no ellipsis
  says so. `unreachable`: a control has no size, or stands outside the window where nothing scrolls it into view. A finding of the first two
  says how much room it lacks and, in a debug build, the line of the application that made the box
  ([ADR-0238](/docs/adr/ADR-0238-flui-driver-protocol.md) §10).
- **`flui-rendering`**: `RenderBox::content_fit`, by which a render object says that it is meant to hold its children or that
  its text has no room, and `PipelineOwner::audit_content_fit`.
- **`flui-cli`**: `flui mcp` serves `audit_screen` without a flag.

### Changed

- **`flui-testing`**: **BREAKING** the end of every test holds the last frame to the three rules too, beside `unnamed`
  (`EndChecks::RULES`); `Tester::expect_finding` names one a test breaks on purpose, and fails when nothing breaks it.
- **`flui-protocol`**: **BREAKING** protocol 0.86. `audit.accessibility` is `audit.screen`, one method for every rule, which
  the application answers.
