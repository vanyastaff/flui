### Fixed

- **A page draws again after the browser's GPU process died.** Until that process runs again the
  browser has no WebGPU adapter to give, which the page took for a system with no GPU at all: its
  canvas stayed empty until it was reloaded. A page that had a GPU once now keeps asking for it.
