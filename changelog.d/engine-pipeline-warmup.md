### Added

- `ProgramDraws` (`new`, `blend_modes`, `quad`, `mesh`), `GpuContext::register_fragment_program` and `GpuContext::unregister_fragment_program` in `flui-engine`: a registered `FragmentProgram`'s pipelines are built ahead of the frames for every format the context draws to, under each blend mode and geometry its `ProgramDraws` names, and kept through a critical memory trim and a device rebuild until the program is unregistered or registered again with fewer draws (ADR-0456 §1). A context keeps at most `MAX_REGISTERED_PROGRAMS` (32) programs and refuses the next with `Error::RegisteredProgramLimit`. `HeadlessRenderer::register_fragment_program` and `HeadlessRenderer::unregister_fragment_program` forward to them.
- `GpuContext::step_warmup` in `flui-engine`: where no worker thread builds a context's pipelines (wasm32, or a refused or ended worker), each call builds a bounded slice of what the sets left to first use; on wasm32 each executor turn that drew calls it with a 2 ms budget (ADR-0456 §4).

### Changed

- On a device with `DUAL_SOURCE_BLENDING`, `flui-engine` draws the shape and the three gradients under `Clear`, `Src`, `Dst`, `DstIn`, `DstOut`, `Plus` and `Modulate` through one dual-source pipeline per sample count, so the fourteen Porter-Duff modes of each take eight pipelines instead of fourteen (ADR-0456 §2).
- The set a format's first frame waits for builds 24 pipelines instead of 36: the filter and advanced blend pipelines and the filtered image's `SrcOver` composite head the worker's list instead (ADR-0456 §3).
