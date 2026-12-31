### Added

- **`flui-cli`**: `flui test --review --page review.html` writes what waits as one HTML file, with the pictures before,
  after and marked side by side and the lines of a layout that differ; `p` in the review writes it too. The page
  runs no script and loads nothing
  ([ADR-0610](/docs/adr/ADR-0610-what-a-test-run-would-change-waits-in-one-store-and-is-taken-as-it-was-seen.md)).
- **`flui-cli`**: `flui drive references list`, `show`, `accept` and `refuse` do what the review does without its
  questions, for a script, and need no app that runs; `list --after <id>` goes on after 100. `flui mcp --caps pixels` lists `references_list` and
  `references_show` for a model, and `--allow references` also `references_accept` and `references_refuse`.
- **`flui-protocol`**, **`flui-driver`**: the rows `references.*`, `flui_driver::references`, which reads the store of
  changed references, and `Authority::References`. A list and an outcome name the project they are of.
- **`flui-driver`**: `untrusted_text::acts_on_text` says which characters a terminal acts on.

### Changed

- **`flui-protocol`**: version 0.103 breaks 0.102. `Authority` gains `references`.
- **`flui-driver`**: `mcp::Host` gains `references`, which names the store of the project the server was started in.
