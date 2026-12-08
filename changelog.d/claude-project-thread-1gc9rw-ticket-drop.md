### Fixed

- **`flui-driver`**: a job's answer nobody receives (its `Ticket` dropped before or after the job answered) is destroyed under containment on whichever thread lets it go, so a value or a job's panic payload whose destructor panics no longer raises from the ticket's destructor on the caller's thread.
