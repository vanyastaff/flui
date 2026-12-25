# flui-engine

The GPU compositor of FLUI: it turns a `flui_layer::Scene` into wgpu draw calls on Vulkan, Metal,
Direct3D 12, WebGPU, OpenGL ES and WebGL2, for every window and offscreen target of a process.

An application does not call this crate. It builds widgets, or draws through a `CustomPaint`, and
`flui-app` drives the engine. You need it to embed FLUI's rendering in a host of your own, or to turn
a scene into an image.

## Entry points

| You are | Use |
|---|---|
| presenting windows | `RasterExecutor` over one `GpuContext`: each window is a slot of one device, and the `SurfaceFactory` that `GpuContext::bootstrap` returns makes its surface |
| rendering without a window: a test, a screenshot, a thumbnail | `HeadlessRenderer::try_new`, which draws a scene to RGBA8 bytes |

Both draw a `Scene`: record on a `flui_painting::Canvas`, put the display list into a picture layer,
and hand the scene over. Nothing below the scene is public.

```text
Scene (flui-layer)
  ▼
RasterExecutor or HeadlessRenderer    a slot of a GpuContext
  ▼
the scene's walk ▶ LayerDispatcher ▶ FramePainter    records the Command IR
  ▼
GpuReplay                             replays it into wgpu passes
```

The constructors are `async`, as wgpu's adapter and device requests are; the caller chooses how to
wait. A frame is synchronous. An embedder that presents to windows can read `flui-app`'s runners for
the whole path.

## Documentation

- [`ARCHITECTURE.md`](ARCHITECTURE.md): the stages of a frame, who owns each state, recovery, caches,
  and the decisions behind them.
- [`CONTRIBUTING.md`](CONTRIBUTING.md): how to build, test and debug the crate.
- [`docs/agents/render.md`](../../docs/agents/render.md): the rules of the render pipeline crates.

## License

MIT OR Apache-2.0
