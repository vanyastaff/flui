### Added

- `SwapMode` (`Paced`, `Adaptive`, `Newest`, `Tearing`), `PresentedMode` and `PresentGrant` at the root of `flui-foundation`, re-exported by `flui-engine`, `flui-app` and `flui::app`, and `AppConfig::swap_mode`, which asks every window how its frames reach the screen (ADR-0462).
- `WindowHandle::present_grant` in `flui-view`: what the window's last presented frame was presented with, the swap mode asked, the present mode granted and whether it may tear.
- `SlotConfig::swap_mode`, `SlotChange::SwapMode`, `RasterBackend::set_swap_mode` and `RasterBackend::present_grant` in `flui-engine`; `RasterOutcome::grant` carries the grant of a presented window frame.
- `FrameRequest::present_grant` in `flui-platform`: a native window's frame request carries its last presented frame's grant to the UI runtime, which hands it to the window's handle.
- `WindowCall::RevealAfterFirstFrame` in `flui-platform`'s testing kit: a `MockWindow`'s observer is told of its first-frame reveal.

### Changed

- A window slot in `flui-engine` configures its surface in the mode its swap mode resolves to where the display paces it (`Paced` `[Fifo]`, `Adaptive` `[FifoRelaxed, Fifo]`, `Newest` `[Mailbox, Fifo]`, `Tearing` `[Immediate, Mailbox, Fifo]`, the first the surface offers); a compositor-paced surface takes `[Mailbox, Immediate, Fifo]` whatever was asked. A configure the surface refuses for its present mode drops that mode for the slot's life and is no frame fault; a lost or outdated surface drops nothing.
- The desktop host in `flui-app` paces a display-paced window granted `Mailbox` or `Immediate` by a refresh deadline after each present, while the window still wants a frame.
