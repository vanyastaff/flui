### Fixed

- `flui-engine`: a surface that stays `Lost` after a reconfigure is no longer reconfigured on every
  frame while the window stays blank: its slot drops it and asks the owner for a new one
  (`flui_engine::Error::SurfaceReplacementNeeded`).
- `flui-engine`: a frame acquired `Suboptimal` now reconfigures the surface right after it
  presents, once per suboptimal episode, instead of leaving it mismatched until the next resize.
- `flui-engine`: a frame whose acquisition reconfigured the surface is planned again, so a partial
  frame no longer fails on the retained target the reconfigure invalidated.
