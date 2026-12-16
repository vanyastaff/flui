### Fixed

- A `KTX2` image that carries its own mip levels, drawn with `FilterQuality::Low`, is filtered
  bilinearly from level zero as `Paint::filter_quality` states, instead of reading its smaller
  levels through the trilinear sampler.
