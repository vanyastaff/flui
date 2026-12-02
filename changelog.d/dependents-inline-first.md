### Changed

- A provider (`Focus`, `Actions`, an `InheritedView` and every element that publishes from `provide`)
  read by one dependent keeps that dependent inline: registering it allocates nothing. The inline
  slot makes each provider's ledger 16 bytes larger, whatever its number of dependents.
