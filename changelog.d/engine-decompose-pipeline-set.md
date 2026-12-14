### Changed

- Decomposed the 2,512-line `pipelines::set` module into focused owners: `pipelines::library` (`PipelineLibrary`), `pipelines::deferred` (`DeferredPipeline` and ADR-0420 background warm-up scheduling), `pipelines::unit_quad` (`QuadPipelineSpec`, `ModuleQuadSpec`, and shared Early-Z depth states), `pipelines::textures` (`TextureCompositePipelines` encapsulating texture composite and image-isolation caches), and `pipelines::effects` (gradient-stop row constants) (`flui-engine`).
