### Changed

- **Workspace layout**: `flui-material`, `flui-cupertino`, `flui-devtools` and `flui-hot-reload`
  moved from `packages/` to `crates/`, so every library crate of the workspace is
  `crates/<name>/` ([ADR-0570](/docs/adr/ADR-0570-every-library-crate-of-the-workspace-is-a-directory-of-crates.md)).
  A path dependency on a checkout names `crates/flui-material` in place of
  `packages/flui-material`; a dependency by version or by `git` is unchanged.
