### Added

- `flui test` names a capture root for the commit it runs, `<target>/flui-captures/<revision>`, so a scenario step that raises writes its frame capture there; `flui test --capture <filter>` writes the capture of every step, for comparison with a failing run by `diff -r`.
