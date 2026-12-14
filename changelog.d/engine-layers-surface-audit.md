### Fixed
- `flui-engine`: reject empty and inverted fractional rects in `tight_attachment_bounds` so offscreen composites do not fall back to full-viewport bounds.
- `flui-engine`: drop obsolete or incompatible `RetainedTarget` slots on full frames and avoid parking incompatible replaced textures in `spare` across resizes or format changes.
- `flui-engine`: guard `WindowSlot::render_immediate` with an RAII drop scope so `end_unmanaged` runs even if presentation unwinds.
- `flui-engine`: skip redundant `include_backdrop_dependencies` scene walks when the next frame is already forced full or has no valid retained target, and skip no-op swapchain reconfiguration in `WindowSlot::set_frame_latency`.
