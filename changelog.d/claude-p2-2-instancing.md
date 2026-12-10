### Changed

- **`flui-engine`**: a 3D scene draws the instances that share a mesh and a material in one instanced draw per pass, from per-instance vertex data, and keeps its bind groups across frames: 1 000 copies of one mesh draw in one shadow call and one colour call, where they drew 2 000 calls, and a warm frame of an unchanged scene creates no bind group ([ADR-0433](/docs/adr/ADR-0433-a-scene3d-draws-each-batch-of-identical-instances-in-one-instanced-draw-and-composites-translucent-ones-through-wboit.md)).
- **`flui-engine`**: translucent 3D mesh instances (`PbrMaterial::alpha_blend`, or a base colour alpha below one) composite through weighted blended order-independent transparency, the same as translucent `CardScene3d` cards, so their order in the scene no longer changes the frame; they were sorted back to front by their centres.

### Added

- **`flui-engine`**: `flui_engine::testing::FramePainter::scene3d_bind_groups_created` and `FrameEncoder::work`, to count the bind groups a painter's 3D scenes create and the GPU work a frame encodes.
