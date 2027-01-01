### Fixed

- `flui-animation`: release `AnimationController` and `ControllerDiagnostics` borrows before invoking status channel or tracing hooks, drain cascading status callback retirements in `ProxyAnimation::drain`, inherit ancestor `FrameTick` policy when unmuting nested `AnimationRegistry` values, suppress spurious value/status notifications and contain panics in `AnimationSwitch`, and guard `-inf` log-sum-exp underflow in `settle_two_exponentials`.

