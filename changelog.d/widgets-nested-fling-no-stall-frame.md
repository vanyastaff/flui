### Fixed

- Fresh animation runs started during an active `AnimationRegistry` frame delivery now anchor to that frame's timestamp, eliminating the one-frame stall when a nested fling hands its residual off to an enclosing scrollable.
