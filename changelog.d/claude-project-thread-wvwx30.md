### Added

- **`flui-cli`**: `flui create` writes what an AI coding agent reads: `AGENTS.md` (the
  project's commands, skills and rules, imported by a one-line `CLAUDE.md`), the skills
  `flui-views`, `flui-tests` and, for an application, `flui-drive` under `.agents/skills/` in
  the [Agent Skills](https://agentskills.io/specification) format, and for an application a
  `.mcp.json` that registers `flui mcp`.
- **`flui-cli`**: `flui analyze` lints the project's agent skills (`SKILL.md` under
  `.agents/skills`, `.claude/skills` and `skills`: front matter, `name` and `description`
  limits, unknown keys outside Claude Code's directory, relative links) before clippy;
  `flui analyze --skills <PATH>…` lints only the skills under those paths, each of which has to
  hold one.
- **`flui-material`**, **`flui-cupertino`**: each package ships a skill in `skills/` for an
  agent writing an application with it; `flui create` does not copy it into a project yet
  (#3517).
