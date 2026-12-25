### Changed

- `flui-engine`: each built-in shader is parsed and validated once a device, where a pipeline of
  another sample count, depth mode or target format parsed it again, and the pipelines a first
  frame waits for compile only the shaders they draw with.
