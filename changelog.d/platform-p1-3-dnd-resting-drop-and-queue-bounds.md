### Added

- `flui-platform`: add `DragImage` and `DragImageError` to `flui_platform::transfer::drag`, with `OsDragRequest::with_image` and `OsDragParts::image` for RGBA8 OS drag preview bitmaps and hotspots.

### Fixed

- `flui-interaction`, `flui-runtime`: close the resting-pointer OS drop race (ADR-0211 §16). `DropTracker::finish` validates the OS-resolved action against the accepting receiver's accepted mask; `DragOwner::deliver` no longer re-hit-tests a resting pointer on `Dropped`; `DragOwner::tick` re-hit-tests incoming OS drags after autoscroll; and `UiRuntime` re-hit-tests resting OS drags via `DragOwner::recheck_resting_offers` after committed frames change the tree under them.
- `flui-native`: bound Wayland and X11 `TransferRequest` waiting queues to `MAX_WAITING = 64` (matching Android), pruning cancelled waiters outside the state borrow and returning `TransferError::Busy` past the cap.
