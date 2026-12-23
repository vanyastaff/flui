### Fixed

- **`flui-engine`**: images, opacity layers, image shaders and external video frames draw on GLES 3.0
  and WebGL2, and so do the translucent meshes and cards of a 3D scene. Their pipelines asked a
  texture for its level count, bound a 24-byte uniform or gave each target a blend of its own, all of
  which those backends refuse, so an Android phone without Vulkan and a browser without WebGPU left
  them out. The translucent ones need a device that draws into half-float targets
  (`EXT_color_buffer_half_float` or `EXT_color_buffer_float`).
- **`flui-engine`**: translucent meshes and cards over each other keep the share of what shows
  through them in a half float, where each layer rounded it to eight bits before. An edge or a face
  may differ by one step of a channel.
