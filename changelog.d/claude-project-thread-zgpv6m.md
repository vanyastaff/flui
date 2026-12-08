### Changed

- **`flui-engine`**: a window's GPU context builds every keyed pipeline of its format on its
  worker thread ahead of the frames that draw with them: after the set a first frame draws with,
  the clip masks, the isolation pipelines, the shape and composite pipelines under every
  fixed-function blend mode, the gradient and image-shader pipelines under each mode they are
  drawn in directly, and the 3D pipelines. The first use of a blend mode, a rounded clip or a 3D
  scene no longer compiles a pipeline on its frame once the worker has reached it. A second
  target format's set is built at its slot's attach; a restored surface, a display colour change
  and a device rebuild order a window's pipelines the same way, and each frame orders what its
  context lacks, so pipelines the context lost come back from the worker
  ([ADR-0420](/docs/adr/ADR-0420-a-contexts-worker-builds-every-keyed-pipeline-ahead-of-the-frames.md)).
- **`flui-engine`**: `RasterCounters::pipeline_builds` counts every pipeline a frame builds. It
  left out the clip mask and 3D pipelines, the three an image-shader cache is made with, a second
  format's set, a library a frame built itself and the presentation blit's, so a frame that built
  one of those reads higher than before.
