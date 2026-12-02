### Changed

- An element that publishes values from its `provide` hook (`Focus`, `FocusScope`, `Actions` and
  the controls built on them among them) and publishes the same one or two types on each rebuild
  allocates nothing for them: each new value takes the allocation of the value of its type it
  replaces.
