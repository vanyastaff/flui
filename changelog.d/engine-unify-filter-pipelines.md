### Changed

- `flui-engine`: consolidated fullscreen replace filter pipeline construction, single-source 3-binding filter pass encoding, and `ClampToEdge` nearest/bilinear GPU sampler creation across `color_matrix`, `mode`, `gamma`, `morphology`, `resample`, `blur`, `advanced_blend`, and `lut` into `filters::pass`, cutting per-format filter sampler creation in `PipelineSet` from ten driver objects to two.

