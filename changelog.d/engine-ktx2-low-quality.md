### Fixed

- **flui-engine**: a `KTX2` image drawn or used as an `ImageShader` with `FilterQuality::Low` is
  filtered bilinearly from level zero, as `Paint::filter_quality` states, whatever its level
  count, instead of reading its smaller levels or straight texels through the hardware sampler.
