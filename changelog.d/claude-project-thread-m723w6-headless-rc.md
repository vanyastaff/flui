### Fixed

- The headless host contains a panic from a window handler's drop when a deferred open was never resolved and the owner goes away without a quit, as it does for a resolved window (ADR-0281).
