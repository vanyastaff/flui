### Fixed

- **`flui-engine`**: a `Shader::Solid` over a box whose sides no `f32` holds is refused with
  `GeometryError::Unrepresentable`, as a gradient over it is, where it drew nothing without an error.
