### Changed

- A frame's top-level 3D scenes are recorded on a worker thread of the painter into command buffers of their own, submitted with the frame's 2D work in one submission and in draw order (ADR-0432). A frame with a scene submits up to four command buffers; `flui_engine::testing::FrameEncoder::finish` returns them as `FrameCommands`, which `wgpu::Queue::submit` takes, and `FrameEncoder::command_buffers` counts them.
- A 3D scene writes its per-instance uniforms in one queue write per kind and binds one bind group per material through dynamic offsets, where it wrote and bound one per instance: a frame of 600 shadowed meshes, 4096 rectangles and 16 translucent cards encodes in about 7 ms of CPU on lavapipe, down from about 25 ms.

### Added

- `flui_engine::testing::FramePainter::set_parallel_encoding` and `worker_recordings`, to compare a frame recorded on the encode worker with the same frame recorded in place.
