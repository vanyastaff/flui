### Added

- **`flui-platform`**: `FrameRequest::resize_step` says that the user's drag of a window's edge stands still until the request returns, so a handler whose frames another thread draws waits for this one ([ADR-0523](/docs/adr/ADR-0523-a-live-resize-on-windows-draws-a-size-before-the-window-takes-it.md)). `SurfaceTarget::frame_sent_notify` tells a window, on its own thread, that a frame of it went to a raster thread; the notice of its present or `frames_settled_notify` follows. `SurfaceTarget::tick_has_room` answers whether that thread may draw a tick of an animation now; one refused is asked for again within its refresh. `SurfaceTarget::tick_settled_notify` tells of one that had room and presents nothing.
- **`flui-engine`**: `ExecutorHandle::await_frames` waits, for at most a given time, until the raster thread settled every frame a slot accepted.

### Changed

- **`flui-app`**: on Windows an application's windows are drawn on one raster thread, as on Wayland, so encoding a frame and handing it to the GPU no longer holds the thread that takes input.
- **`flui-engine`**: `RasterBackend` gains `frame_not_presented`, `tick_has_room` and `tick_not_presented`, all required.
- **Breaking, `flui-engine`**: `DETACH_DEADLINE` is `WEDGED_AFTER`, five seconds in place of two: how long a raster thread gets nothing done before an owner that waits for it gives it up.
- **Breaking, `flui-view`**: `DevReloadHook::draws_scenes` is a required method: a hook answers whether its `scene_frame` draws. An application whose hook says so draws its windows on the thread that runs its loop.

### Fixed

- **`flui-app`**: a scene plugin (`flui_hot_reload::ScenePluginHook`, installed with `AppConfig::dev_reload`) draws in a window of the Wayland host, which drew the widget tree in its place.
- Linux and Windows: a window that opens or closes while the raster thread draws for over two seconds, as a first frame that builds its pipelines does, no longer stops the drawing of every window.
