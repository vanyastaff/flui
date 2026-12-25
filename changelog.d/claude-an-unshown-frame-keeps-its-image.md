### Fixed

- **`flui-engine`**: on Vulkan, a window whose frames failed after they were given an image of the
  swap chain (a scene past the engine's limits, a panic in the host's part of a present) is
  presented to again. Each such frame cost the window one of its images, so after as many of them
  as the swap chain has images, three on most drivers, the window showed nothing more until it was
  resized and every frame waited a second for an image. The frame after such a one now makes a new
  swap chain first.
- **`flui-engine`**: on Direct3D 12, a frame that unwinds gives its image back to the swap chain,
  which counted it as lent for as long as the chain lived.
