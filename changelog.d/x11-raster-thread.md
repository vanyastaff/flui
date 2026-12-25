### Changed

- **`flui-app`**: on X11 an application's windows are drawn on one raster thread, as on Wayland and Windows, so encoding a frame and handing it to the GPU no longer holds the thread that takes input, and an animation of the renderer's goes on while that thread is busy ([ADR-0305](/docs/adr/ADR-0305-one-gpu-context-serves-every-surface-through-a-raster-executor.md) §10).
- **`flui-native`**: an X11 window changes its extended `_NET_WM_SYNC_REQUEST_COUNTER` to answer a resize alone, no longer twice for each frame under a window manager that synchronises frames (mutter), which then sends the window two messages less a frame. A frame of the GPU's reaches the window as one present, so no compositor shows it half drawn.
- **`flui-platform`**: `SurfaceTarget::frames_settled_notify` takes a `SettledFrames` in place of `Option<FrameStamp>`: it says of a frame that will not present whether it changed nothing (`Unchanged`) or was not drawn (`Undrawn`), and `All` stands for `None`.
- **`flui-engine`**: `RasterBackend::frame_not_presented` takes the same `SettledFrames` in place of a `FrameStamp`.

### Fixed

- **`flui-native`**: an event of an X11 window, a key press among them, no longer waits for the next one where the graphics driver read it: Mesa's Vulkan swap chain reads the connection it presents on from a thread of its own, and that was the connection of the windows. A renderer now has one to itself ([ADR-0305](/docs/adr/ADR-0305-one-gpu-context-serves-every-surface-through-a-raster-executor.md) §2).
