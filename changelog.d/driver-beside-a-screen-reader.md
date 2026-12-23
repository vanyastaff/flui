### Changed

- `flui_driver::lane::windows::activity::foreign` is now `LaneKeys::foreign`, which keeps the keys the lane sent and takes whether a screen reader runs. `Observed::Key` names its virtual key.

### Fixed

- `flui-driver`'s Windows lane drives an app while a screen reader runs. NVDA takes the keys it has commands for and sends them on itself, which the lane took for the person's own and ended the run (`interrupted_by_user`). While a screen reader says that it runs, the lane now takes an injected key for its own when it sent that same key before.
