### Added

- **`flui-driver`**: `Explore::audits` holds every screen an exploration comes by to the rules of `audit.screen` and tells
  each kind of defect once in `Exploration::defects`, with its element and the shortest way there.
- **`flui-cli`**: `app_explore` of `flui mcp` and `flui drive explore` tell the defects of the screens they came by.
- **`flui-protocol`**: protocol 0.96: `audits`, `defects`, `more_defects`, `not_checked` and `truncated` of the answer to
  `app.explore`.
