### Security

- **flui-engine**: a DXGI shared handle whose resource is not a single-level, single-layer 2D
  texture of the surface's size in the declared format's `DXGI_FORMAT`, in the driver's layout and
  open to shader reads, is refused
  `SurfaceRefusal::Layout`, instead of being wrapped and sampled as texels it does not hold.
