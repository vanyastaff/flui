### Changed

- **`flui-engine`**: a window frame that redraws part of its surface hands the compositor the
  rects it redrew through wgpu's `Queue::present_with_damage`, in device pixels clamped to the
  surface; a full frame, and the first one after a resize, a reconfigure or a lost surface,
  hands it the whole image. wgpu passes the rects on to Vulkan with `VK_KHR_incremental_present`
  and to EGL with the swap-buffers-with-damage extension; DX12, Metal, WGL and the Web ignore them.
