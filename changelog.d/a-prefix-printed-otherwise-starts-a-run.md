### Fixed

- `RouterHandle::go` to a location that differs in its query and in how a `#[nest]` prefix is
  written, where the prefix parameter's `==` takes both spellings for equal, opens the shell of the
  new prefix. It kept the shell of the old one, and `Restore::park` then refused the tabs saved with
  that stack.
