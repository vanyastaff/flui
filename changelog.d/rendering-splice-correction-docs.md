### Changed

- Updated `flui-rendering`'s `ARCHITECTURE.md` and `virtualization` docs (`AnchorCorrection`, `SplicedAnchor`, `Virtualizer::splice`) to state ADR-0417's rule for structural-edit scroll corrections and document that `Virtualizer::splice` retains its `anchor` parameter and `SplicedAnchor` return value for pure index callers.
