### Added

- `flui-layer`: `SubtreeCullScratch`, `SceneVersion::subtree_cull_with` and `SubtreeCull::into_scratch` reuse the cull path buffer across frames so deep scene walks allocate nothing once warmed (ADR-0463 §6).
- `flui-foundation`: `LayerFault::name` and `LayerFault::from_name` for stable telemetry serialization.
- `flui-runtime` and `flui-devtools`: `frame telemetry` events and Chrome trace exports carry `first_left_out_kind` and `first_left_out_{x,y,width,height}` so captures report the first left-out region alongside `chunks_left_out`.

### Fixed

- `flui-engine`: `ExternalTextureRegistry` tracks per-slot bounds left out for unregistered external textures and marks them on the slot's `DamageTracker` when that id registers (ADR-0463 §3).
- `flui-engine`: rewinding a faulted `ChunkScope` releases glyph atlas pins that only the rewound list acquired in the current frame so an atlas at its device limit can evict them immediately (ADR-0463 §1).
