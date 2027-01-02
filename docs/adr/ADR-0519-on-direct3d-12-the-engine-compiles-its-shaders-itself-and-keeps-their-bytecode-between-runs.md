# ADR-0519: On Direct3D 12 the engine compiles its shaders itself and keeps their bytecode between runs

- **Status:** Implemented (2026-12-24)
- **Date:** 2026-12-24
- **Supersedes:**
  [ADR-0456](ADR-0456-off-frame-pipeline-warmup-folds-dual-source-blends-and-retains-precompiled-programs.md)
  option 11, not chosen there;
  [ADR-0305](ADR-0305-one-gpu-context-serves-every-surface-through-a-raster-executor.md) §1's clause that nothing
  is kept between runs on a backend but Vulkan
- **Superseded-by:** [ADR-0646](ADR-0646-the-engine-ships-the-direct3d-bytecode-of-its-own-shaders.md)
  for the first launch only: its consequence that a first launch compiles as before, and the bytecode shipped with an
  application that option 2 leaves unbuilt
- **Related:**
  [ADR-0513](ADR-0513-a-pipeline-is-built-once-a-device-by-whoever-needs-it-first-and-found-in-one-table.md)
  §1 (the one place a pipeline is created) and §4 (when what is kept is saved);
  [ADR-0081](ADR-0081-workspace-tiers-and-reach-facts.md) (the engine reaches `windows` through
  `wgpu` alone); [gaps](../gaps.md#a-frame-can-still-build-a-pipeline)
- **Sources:** `gfx-rs/wgpu` 31.0.1: `wgpu-hal/src/dx12/device.rs:255-440` (a stage's text and the cache of one
  process), `:969-1420` (the registers of a root signature), `wgpu-hal/src/dx12/shader_compilation.rs:223-280`,
  `wgpu-types/src/features.rs:1063-1084`; Dawn at `943a1a2d7a7c`, `src/dawn/native/d3d12/ShaderModuleD3D12.cpp`
  (`ShaderModule::Compile`: `DAWN_TRY_LOAD_OR_RUN`, `BlobCache::EnsureStored`, the compiler's version in the
  request); `gpui` 0.2.2 `build.rs` (`compile_shaders`)

## Context and problem statement

wgpu compiles a shader for Direct3D 12 with FXC, the compiler Windows ships, and forgets the result with the
process. The driver keeps what it made of the bytecode; nobody keeps the bytecode. So every launch of a
FLUI application compiles every shader it draws with again, and ADR-0513's warm-up does it on up to eight threads
beside the application's own start.

Measured on Windows 11 and an i9-13900K with `flui-engine` at opt-level 3 (2026-12-24, one process a run, medians of 5;
the driver's cache warm):

| First frame, 1280 by 720 | UHD 770 | RTX 3070 Ti |
|---|---|---|
| Rounded rows with text | 32 ms | 29 ms |
| The same with a gradient, a rounded clip and a circle | 196 ms | 196 ms |

The second row is the gradient's fragment shader: FXC takes about 170 ms for it, on one thread whatever the machine
has. The whole key space of a window's format is ten seconds of processor time at each start, and the warm-up is done
six to ten seconds after the process began.

Scope: `flui-engine` (`device/bytecode.rs`, its modules `hlsl` and `fxc`, `pipelines/store.rs`). How does the second launch
of an application compile no shader, without ever drawing with another shader's code?

Targets:

| Target | Bar | Held by |
|---|---|---|
| Shaders compiled by a launch that draws what an earlier one drew | 0, by the engine and by wgpu | `a_second_launch_compiles_no_shader_and_draws_the_same` (Direct3D 12) |
| Pixels of a pipeline made from kept bytecode against one wgpu made from the text | equal but for one step of 255 | the same test |
| Stages the engine writes otherwise than wgpu does | 0 of every pipeline of a window and of an application's program | `every_stage_is_the_text_wgpu_compiles` (Direct3D 12) |
| Stages with no HLSL of the engine's | 0 | `every_stage_is_written_as_hlsl_and_refused_bytecode_is_left_to_wgpu` (every platform) |
| A stored value that is torn, foreign or refused by the driver | the launch draws as if nothing was stored | `a_payload_cut_short_is_refused`, `bytecode_is_saved_and_found_by_the_next_context_and_by_a_rebuilt_device`, `what_is_refused_is_not_used_again_nor_saved`, `bytecode_is_at_fault_only_where_the_device_takes_the_text` |

And one no test can hold: the second row's first frame takes under 30 ms on both adapters from the second launch
on. A timed run answers for it: 18 and 16 ms (More information).

## Decision drivers

- A pipeline never draws with bytecode of another shader, another binding layout or another compiler.
- What the driver or the compiler refuses costs time and no picture.
- An application's own programs gain as much as the engine's shaders.
- No new dependency on Windows' bindings, and no fork of wgpu.
- An update of wgpu that changes its rules is seen by a test and not by a user.

## Considered options

1. Leave it to threads and to the driver's cache, as ADR-0456 does.
2. Compile the engine's shaders as the application is built.
3. Keep the bytecode on disk, found by the text it was compiled from.
4. Have wgpu keep it: a `PipelineCache` for Direct3D 12, upstream.
5. Compile with DXC in place of FXC.

## Decision

Chosen: option 3.

### §1. A stage is found by the text the compiler is given

The engine writes a stage's HLSL as wgpu would (§2), and a hash of that text, the entry point's name and the profile
is the stage's key: 128 bits of SipHash-2-4, which the graph has already, where SHA-256 would add seven packages to
guard a value whose writer could write the bytecode itself. What bytecode is made from is that text and the compiler,
and the stored value as a whole is named by the compiler: its flags, and the size and the time of its file, which an
update of Windows changes. So no version has to be raised by hand: a changed shader, a new release of naga or of
wgpu, another binding layout or another constant writes another text, and one that writes the same text needs the same
bytecode. No adapter and no driver has a part in it, and one value serves every adapter of the machine.

The text is written at every launch: 0.55 s of processor time for the 408 pipelines of a window, on the warm-up's
threads, where FXC takes ten. A key that names less than the text (the WGSL and the versions) would spare that too; it
would have to name everything that shapes the text, and is not built.

### §2. The engine assigns the registers wgpu will bind

HLSL names a register for each binding, and wgpu chooses them as it makes the pipeline's root signature, which it
exposes nowhere. `hlsl::options` assigns them by the same rules, for the three kinds of binding the engine's layouts
have:

- constant buffers and textures are counted by kind across the groups, in the order of the bindings;
- a sampler is an index into wgpu's one sampler heap: its register is its number among the group's samplers, and
  the group's buffer of those indexes takes the texture register after the group's last texture;
- a uniform buffer with a dynamic offset takes the next constant buffer register after the group's others, and is
  read with a check of its bounds;
- the heap itself is seen twice, as samplers from register 0 and as comparison samplers from register 2048;
- the buffer of a draw's first vertex and first instance takes the constant buffer register after all of them.

A layout with any other binding (a storage buffer, an array of textures) has no HLSL here, and its pipelines are
wgpu's to compile. The rules are held against wgpu itself: `every_stage_is_the_text_wgpu_compiles` hears the text
wgpu logs as it compiles each pipeline of the engine and compares it with the engine's, byte for byte. A wgpu whose
text differs fails there.

### §3. A pipeline is created from bytecode, and from its text where that fails

Whoever needs a pipeline makes a `PipelineRequest`, whose `create` is the one place a pipeline is created (ADR-0513
§1). It asks for the bytecode of both stages first and hands it to wgpu as passthrough modules. It leaves the pipeline
to wgpu, which compiles the WGSL as on every other backend, where:

- the device has no `Features::PASSTHROUGH_SHADERS`, or the application gave the context no storage;
- naga writes no HLSL for a stage, or the compiler refuses it: wgpu then reports what is wrong with the text;
- Direct3D refuses the pipeline, which two error scopes around the create hear. Where it then takes the text, the two
  stages' bytecode is at fault: this run uses it no more, and the next save leaves it out.

The compiler is `D3DCompile` of the system's `d3dcompiler_47.dll`, loaded from the system's directory alone, with
wgpu's flags for a release build. A debug build of wgpu asks for no optimization; kept bytecode is always optimized,
so a debug build of an application draws at the speed of a release one after its first launch.

### §4. The bytecode is kept beside Vulkan's cache, under the same name

```rust
// crates/flui-engine/src/pipelines/store.rs
/// `PipelineStore` holds one of:
enum Kept {
    /// Vulkan: `wgpu::PipelineCache`, whose data is the driver's.
    Driver(DriverCache),
    /// Direct3D 12: the engine's own.
    Bytecode(Bytecode),
}
```

- `GpuContext::load_pipeline_cache` reads the value ADR-0305 §1 describes, its envelope and its digest included. The key
  in the envelope is the adapter's on Vulkan and the compiler's here, so neither reads the other's value.
- The payload is entries one after another: the key, how many runs in a row passed it by, the length and the
  bytecode. A payload that does not divide into entries is emptied and the launch starts cold.
- The warm-up saves as ADR-0513 §4 says. A run that compiled nothing and had nothing refused writes nothing.
- A stage has one place, among what earlier runs left or among what this one compiled, and does not move from one to
  the other, so a save on one thread misses nothing another is taking.
- A save writes what this run used, then what earlier runs left, the latest used first, up to 32 MiB. An entry
  no run uses is written by sixteen such runs and left out by the next: a save happens only where something was
  compiled, so an application whose shaders do not change keeps everything, and one that is updated sheds the old
  ones. A stage first used after a save that had it down as passed by has the next save write it as used.
- Bytecode belongs to no device, so a rebuilt device starts with all of it.
- Desktop applications with neither an identifier nor a directory of their own share one value (ADR-0305 §1): an entry
  is found by the text and the compiler, so one draws with what another compiled. They also age each other's entries
  and overwrite each other's saves, so a stage of one may be compiled again after enough launches of the others.

### Failure paths

- *The stored value is torn, altered or another compiler's.* The envelope or the payload refuses it, and the launch
  compiles as a first one does.
- *The stored value is forged.* Whoever can write the application's own storage can replace the application's data
  too. `load_pipeline_cache` stays an `unsafe fn` whose caller promises that nothing else writes the name, and Direct3D
  checks the container's own checksum before a driver sees it.
- *The system has no `d3dcompiler_47.dll`.* The context keeps nothing, and wgpu compiles; it needs the same file or a
  DXC of its own.
- *An application ships a `d3dcompiler_47.dll` of its own.* wgpu may load that one. The engine loads the system's by its
  whole path, and keeps what that one compiled.
- *Two threads need one stage.* One compiles, and the other waits for that stage alone (`InternTable`, ADR-0513 §1). No lock
  is held while the compiler runs.
- *A save runs while a stage is compiled.* The stage is in that save or in the next: it is marked unsaved after it can
  be found.
- *The storage panics in a save.* The panic is contained (ADR-0513 §4), and the next save writes everything again. A
  write that fails later is not heard of: the next launch compiles what it lacks.
- *Two processes of one application save.* The last one's value stays, whole; what the other compiled is compiled again.
- *The device is out of memory in a create, or asked for what it cannot do.* Direct3D refuses the bytecode and then the
  text. The pipeline's error goes where it went before (ADR-0513's failure paths), and the bytecode, which was not at
  fault, stays.
- *The device is lost between the two creates.* wgpu says nothing of a create on a lost device, so the bytecode is taken
  to be at fault, and those two stages are compiled once more.
- *A subscriber panics, or waits for the raster thread.* Why a pipeline was left to wgpu is logged once the pipeline is
  there and its place is let go, as ADR-0513 has it for the seam's own event.

### Consequences

- Good, because from the second launch on nothing the warm-up builds is compiled on Direct3D 12, the application's
  registered programs included. A pipeline a frame builds by itself is saved with the warm-up's next order (ADR-0513 §4),
  so a program that is never registered, first drawn when nothing is ordered any more, is compiled at every launch.
- Good, because the first launch runs the compiler wgpu runs, and once a stage.
- Good, because an update of the engine compiles only the stages whose text changed.
- Bad, because the engine repeats the register rules of `wgpu-hal`. A test on Direct3D 12 compares them; it runs where
  the Windows suites run, nightly, and not on a pull request.
- Bad, because the engine calls the compiler through declarations of its own: three functions of the loader, the
  compiler's one and the table of a blob's methods.
- Bad, because wgpu knows nothing of the shaders in a passthrough module: a uniform buffer bound shorter than the shader
  reads is refused at the draw on every other backend, and read past its end here. The same pipelines draw in the
  Vulkan suites, which would refuse it.
- Good, because what naga read of a shader, about 21 MiB for a window's 69, goes as the warm-up ends, where wgpu's
  modules keep it with their pipelines on the other backends ([gaps](../gaps.md#a-frame-can-still-build-a-pipeline)).
- Bad, because a pipeline asked for after that reads its two shaders again, with bytecode kept too, since the bytecode is
  found by the HLSL. What was read then stays until a later warm-up ends or the device goes; so does what a context reads
  that orders none, a headless renderer.
- Bad, because the bytecode is held in memory while the context lives, for the pipelines still to come: 1.2 MiB for
  the key space of a window, which is also what is stored.
- Neutral, because a first launch after installation compiles as before.

### Confirmation

- The tests the targets name. The two on Direct3D 12 are in `gpu_context/bytecode_tests.rs`, compiled on Windows alone and
  passed on an RTX 3070 Ti.
- `device/bytecode/tests.rs`, on every platform, with a compiler that answers the text itself:
  `a_run_finds_the_bytecode_of_the_one_before`, `a_stage_that_differs_in_anything_has_bytecode_of_its_own`,
  `threads_that_ask_for_one_stage_compile_it_once`, `a_payload_written_beside_other_threads_lacks_nothing`,
  `bytecode_no_run_uses_goes_after_a_while`, `bytecode_used_after_a_save_does_not_age`,
  `each_binding_is_read_from_the_register_wgpu_gives_it`.
- `bytecode_is_saved_and_found_by_the_next_context_and_by_a_rebuilt_device` in `pipelines/store.rs`.

## Pros and cons of the options

### 1. Threads and the driver's cache

- Good, because it is there, and shortens the first launch too.
- Bad, because one shader is one thread's: a first frame with a gradient waits 200 ms at every launch. A shader cut in
  two, or written for the compiler, would shorten that wait and the first launch's, beside any of these options.
- Bad, because ten seconds of processor time at each start is an application's own time on a machine with two cores.

### 2. Compile as the application is built

GPUI's build script runs `fxc.exe` over its one HLSL file in a release build and links the bytecode.

- Good, because the first launch gains as well.
- Bad, because an application's fragment programs come from its own crates or arrive while it runs: they would
  compile at every launch.
- Bad, because the registers, and with them the text, follow from the layouts and constants a running engine puts
  together: the build would need the list of every pipeline ahead of the engine that knows it.
- Bad, because FXC runs on Windows, and FLUI's Windows build is made on Linux too.

Open on top of option 3 for the first launch: a value written by a run of the packaged application could ship with it,
since §1's key needs nothing of the machine. Not built.

### 3. Bytecode on disk, by its text

Dawn, Chromium's WebGPU, does this: a compile is a request whose fields are the program, the binding layout and the
compiler's version, looked up in a cache of blobs the browser keeps on disk.

- Good, because the key is the compiler's whole input.
- Good, because an application's program is a shader like any other.
- Bad, because the engine has to know wgpu's registers (§2).

### 4. A cache in wgpu

- Good, because every user of wgpu gains, and no rule is copied.
- Bad, because `wgpu::PipelineCache` is created empty or from data at once and has no entry for a stage; what it would be for
  Direct3D 12 is an open design upstream, and FLUI would wait for its release.

If wgpu grows one, `CacheBackend::Bytecode` goes and `KeptCode::Driver` serves both backends.

### 5. DXC in place of FXC

- Good, because DXC writes shader model 6, and wgpu can use it in FXC's place.
- Bad, because it is a library to ship beside the application or to link in, where FXC is a part of Windows, and it
  still compiles at every launch.

## More information

- The result, on the same machine and day, milliseconds, medians of 5 runs of a process each. The file is read before the
  first frame, which is counted from the context's readiness.

  | First frame | Nothing kept, UHD 770 | Kept | Nothing kept, RTX 3070 Ti | Kept |
  |---|---|---|---|---|
  | Rounded rows with text | 32 | 15 | 29 | 13 |
  | The same with a gradient, a rounded clip and a circle | 196 | 18 | 196 | 16 |

  With the file the warm-up is done 0.7 to 0.8 s after the process began.
- A program the driver has never seen gains nothing from the file: Intel's driver spends 160 to 250 ms in each new root
  signature. Its first frame on the UHD 770 takes 1.2 s, where it took 2.5 with every layout made ahead of the first
  pipeline ([ADR-0513](ADR-0513-a-pipeline-is-built-once-a-device-by-whoever-needs-it-first-and-found-in-one-table.md) §1,
  [gaps](../gaps.md#a-frame-can-still-build-a-pipeline)).
