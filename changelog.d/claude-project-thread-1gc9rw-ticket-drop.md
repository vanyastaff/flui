### Fixed

- **`flui-driver`**: a `Ticket` dropped after its job answered destroys the answer under containment, so a value or a job's panic payload whose destructor panics no longer raises from the ticket's destructor on the caller's thread.
