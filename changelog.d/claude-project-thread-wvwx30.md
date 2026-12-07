### Added

- **`flui-cli`**: `flui create` writes what an AI coding agent reads: `AGENTS.md` (the
  project's commands, skills and rules, imported by a one-line `CLAUDE.md`), the skills
  `flui-views`, `flui-tests` and, for an application, `flui-drive` under `.agents/skills/` in
  the [Agent Skills](https://agentskills.io/specification) format, and for an application a
  `.mcp.json` that registers `flui mcp`.
- **`flui-cli`**: `flui analyze` lints the project's agent skills (`SKILL.md` under
  `.agents/skills`, `.claude/skills` and `skills`: front matter, `name` and `description`
  limits, unknown keys, relative links) before clippy; `flui analyze --skills <DIR>…` lints
  only the skills under those directories.
- **`flui-material`**, **`flui-cupertino`**: each package carries a `skills/` skill for an
  agent writing an application with it.
