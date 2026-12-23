### Changed

- CI: a pull request that compiles also renders the workspace's documentation with warnings
  denied ([ADR-0484](/docs/adr/ADR-0484-a-pull-request-renders-the-documentation-with-warnings-denied.md)).
  The engine's unit tests and GPU readbacks run in the `test` job's two workspace parts, from their build,
  several at a time on Linux.
