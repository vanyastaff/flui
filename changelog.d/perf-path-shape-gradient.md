### Changed

- `flui-engine`: route gradient- and solid-shader `Path::rectangle` and `Path::from_rrect` fills through `draw_rect` / `draw_rrect`'s analytic `ShaderGeometry::RoundedBox` path instead of CPU lyon tessellation, cutting `S3_gradients_blends` on Vulkan from 7.14 ms to 2.38 ms.
