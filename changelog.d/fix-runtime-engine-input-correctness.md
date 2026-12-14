### Fixed

- `flui-engine`: call `DeviceDomain::poll` after resource drops in `GpuContext::reclaim`, `detach`, `release`, and `set_visibility(false)`, reclaim transient pools when detaching the last window slot, and evict idle `TexturePool` entries after 120 frames.
- `flui-engine`, `flui-testing`: box `FramePainter` in `GpuContext` and `UiRuntime` in `HeadlessHost` so debug runs fit safely on 2 MiB worker-thread stacks.
- `flui-runtime`: keep covered windows with an attached assistive client refreshing semantics at 1 Hz even on `OccludedSurface::Discarded` hosts, and treat pending semantics enablement or full republish requests as retained frame work.
- `flui-widgets`: ignore extra command modifiers (`Meta`, `Alt`, `Control`) on default `EditableText` and `SelectionArea` navigation and editing keys instead of falling through to unmodified actions.
- `flui-widgets`: preserve visible blank paragraphs when copying multi-line `SelectionArea` text with semantics enabled.
- `flui-widgets`: guard `EditableText` IME caret projection against behind-camera and non-finite perspective transforms, and unproject text hit-testing points with `Matrix4::unproject_to_plane`.
