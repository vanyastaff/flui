### Changed

- An element that publishes values from its `provide` hook (`Focus`, `FocusScope`, `Actions` and
  the controls built on them among them) allocates nothing for a value of a type it published
  before: the new value takes the allocation the value it replaces leaves.
