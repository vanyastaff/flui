### Added

- `SwapMode` (`Paced`, `Adaptive`, `Newest`, `Tearing`), `PresentedMode` and `PresentGrant` in `flui_foundation::present`, re-exported by `flui-engine`, `flui-app` and `flui::app`, and `AppConfig::swap_mode`, which asks every window how its frames reach the screen (ADR-0462).
- `SlotConfig::swap_mode`, `SlotChange::SwapMode`, `RasterBackend::set_swap_mode` and `RasterBackend::present_grant` in `flui-engine`; `FrameOutcome::presented` carries the grant of a presented window frame.
- `FrameRequest::present_grant` in `flui-platform`: each native window's frame request reports what its last presented frame was presented with.

### Changed

- A window slot in `flui-engine` configures its surface in the mode its swap mode resolves to where the display paces it (`Paced` `Fifo`, `Adaptive` `FifoRelaxed`, `Newest` `Mailbox`, `Tearing` `Immediate`, each else down to `Fifo`); a compositor-paced surface keeps `Mailbox`, else `Immediate`. A configure or a present the surface refuses in a mode other than `Fifo` drops that mode for the slot's life and is no frame fault.
- The desktop host in `flui-app` paces a display-paced window granted `Mailbox` or `Immediate` by a refresh deadline after each present.
