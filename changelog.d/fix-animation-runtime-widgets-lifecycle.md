### Fixed

- `flui-animation`: skip `AnimationSwitch` value notifications if `on_switched` disposed or dropped the switch.
- `flui-runtime`: include running unpaused `Vsync` animations in `has_frame_work()`, gate animation continuation wakes against closing/abandoned/saturated/backoff presentations, exclude abandoned devices from `UnsettledReason::Ticker`, keep VRR high refresh rate active while raster-side `MotionTrack`s are moving, and schedule a `DemandGovernor` recheck deadline at finite track rest so VRR releases cleanly after settling.
- `flui-widgets`: release `secondary_parent` borrow before `ProxyAnimation::set_parent` and transition `Hopping` to `Direct` on switch in `TransitionRoute`, stop returning settled tracks from `TrackedMotion::track()`, defer `PropertyMotion` relay mutation/drop until `MotionUpdate::run_with` commits, and propagate `AnimatedSwitcher` duration/reverse-duration updates to current and outgoing entry controllers.
- `flui-material`: stop and unbind repeating controllers in `LinearWavyProgressIndicator` and `CircularWavyProgressIndicator` under `MotionPolicy::Reduce` or disabled `TickerMode`.
