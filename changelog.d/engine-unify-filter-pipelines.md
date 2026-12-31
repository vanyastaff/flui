### Changed

- `flui-engine`: consolidated fullscreen replace filter pipeline construction and filter sampler creation across `mode`, `gamma`, `morphology`, `resample`, `blur`, `advanced_blend`, and `lut` into `filters::pass`, cutting per-format filter sampler creation in `PipelineSet` from ten driver objects to one.

