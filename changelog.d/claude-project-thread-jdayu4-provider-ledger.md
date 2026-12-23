### Changed

- `InheritedElement::dependents()` is removed; tests read the dependents of a provider with `BuildOwner::inherited_dependents(id)` under the `testing` feature. An inherited scope is a chain of one layer per provider instead of a copy of the nearest providers' types, so a `RawButton` holds 4581 bytes instead of 4710.
