### Changed

- **`flui-engine`**: a window's GPU context builds every keyed pipeline of its format on its
  worker thread ahead of the frames that draw with them: after the set a first frame draws with,
  the clip masks, the isolation pipelines, every fixed-function blend mode of the shape,
  composite, gradient and image-shader pipelines, and the 3D pipelines. The first use of a blend
  mode, a rounded clip or a 3D scene no longer compiles a pipeline on its frame, a second target
  format's set is built at its slot's attach, and a device rebuild builds the new device's
  pipelines the same way
  ([ADR-0419](/docs/adr/ADR-0419-a-contexts-worker-builds-every-keyed-pipeline-ahead-of-the-frames.md)).
- **`flui-engine`**: `RasterCounters::pipeline_builds` counts every pipeline a frame builds. It
  left out the clip mask and 3D pipelines, the three an image-shader cache is made with, a second
  format's set, a library a frame built itself and the presentation blit's, so a frame that built
  one of those reads higher than before.

### Fixed

- **`flui-engine`**: the pipeline cache kept between runs on Vulkan holds every pipeline the
  worker built, not only the first format's first set, and the image cache's mipmap downsampler is
  created through it.
