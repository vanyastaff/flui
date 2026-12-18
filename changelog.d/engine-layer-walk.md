### Added

- `RasterCounters::chunks_left_out` and `RasterCounters::first_left_out`, with
  `flui_foundation::LeftOut` and `LayerFault`: the display lists and effect layers a frame left
  out for a fault of their own, and the kind and device pixels of the first (ADR-0463). The
  `frame telemetry` event and the devtools timeline carry `chunks_left_out`.

### Changed

- A display list or an effect layer whose recording meets a fault of its own (a geometry value
  the engine cannot represent, an unregistered external texture, a backdrop or image filter the
  engine cannot draw) is left out of its frame and the rest of the scene draws, where the whole
  frame failed before; limits, a mask shader without a lowering and errors raised when an effect
  closes still fail the frame (ADR-0463).
- A display list left unbalanced by its producer is closed where it ends, so its siblings draw
  untransformed and into their parent's target.
- A full frame no longer records a display list nothing of which lands on the surface, under the
  clips above it. A row a scroll brings under a clip therefore records on the frames that admit
  it to the recording cache, where before the first frame recorded every row, the hidden ones
  included.
