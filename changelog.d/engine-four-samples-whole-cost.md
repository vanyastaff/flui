### Fixed

- A window near the memory ledger's hard limit draws a pass with tessellated edges at one sample where
  the copy it is seeded from does not fit beside its attachment. Such a frame failed with
  `Error::PreparedResourceLimit` and was not shown (ADR-0551).
