### Changed

- A provider (`Focus`, `Actions`, an `InheritedView` and every element that publishes from `provide`)
  read by one dependent keeps that dependent inline: registering it allocates nothing.
