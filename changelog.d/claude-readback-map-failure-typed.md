### Fixed

- `HeadlessRenderer::render_scene` and `render_layer_tree` in `flui-engine` return `Error::DeviceLost` when wgpu refuses to map the readback buffer because the device is gone, instead of panicking with a `BUG:` message.
