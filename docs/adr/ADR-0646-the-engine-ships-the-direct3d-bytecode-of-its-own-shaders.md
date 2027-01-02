# ADR-0646: The engine ships the Direct3D bytecode of its own shaders, found by their text

- **Status:** Implemented (2027-01-02)
- **Date:** 2027-01-02
- **Supersedes:**
  [ADR-0519](ADR-0519-on-direct3d-12-the-engine-compiles-its-shaders-itself-and-keeps-their-bytecode-between-runs.md)
  for the first launch only: its consequence that a first launch compiles as before, and the paragraph of its
  option 2 that leaves bytecode shipped with an application unbuilt
- **Related:**
  [ADR-0513](ADR-0513-a-pipeline-is-built-once-a-device-by-whoever-needs-it-first-and-found-in-one-table.md)
  §4 (the warm-up that asks for the bytecode, and its likely list);
  [gaps](../gaps.md#a-frame-can-still-build-a-pipeline)
- **Sources:** Rune at its main of 2027-01-01, `scripts/precompile-dxbc-shaders.ps1` and the `*.dxbc` files it writes;
  Hayai at its main of 2027-01-01, `src/platform/windows.rs:180`; `gpui` 0.2.2 `build.rs` (`compile_shaders`);
  `mozilla/fxc2@807d26f4e4e9` (`dll/`)

## Context and problem statement

From its second launch on, an application compiles no shader on Direct3D 12 (ADR-0519). The first launch after an
installation still compiles every one, and it is the launch a user judges an application by.

FXC (`d3dcompiler_47.dll` 10.0.17134, wgpu's flags, run under Wine on a 4-core cloud machine, 2027-01-01) takes this
long for the fragment stages a plain page draws with, each alone:

| Stage | Time |
|---|---|
| Shadow | 318 ms |
| Rounded rectangle under a clip | 308 ms |
| Glyphs under a clip | 295 ms |
| Linear gradient | 146 ms |
| Every stage of an ordinary window, 184 of them | about 30 s of processor time |

The first frame waits for the stages it draws with, and the warm-up then keeps several cores busy for seconds.
Other flags do not help: skipping validation or optimizing more takes as long, and no optimization takes half the
time for code 1.8 times larger.

Scope: `flui-engine` (`device/bytecode.rs`, `device/bytecode/shipped.rs`) and `tools/shipped-bytecode.sh`. How does the
first launch compile none of the engine's shaders, without ever drawing with the code of another?

Targets:

| Target | Bar | Held by |
|---|---|---|
| Shaders of the engine the first launch compiles | 0, by the engine and by wgpu | `a_first_launch_compiles_no_shader_of_the_engine_and_draws_the_same` (Direct3D 12) |
| Stages of a window with no shipped bytecode | 0 | `every_shader_of_the_engine_is_shipped_as_bytecode` (every system) |
| Pixels drawn from shipped bytecode against the text's | equal but for one step of 255 | the first test |
| What the table adds to an application for Windows | under 400 KB, and nothing on another system | the size of `shipped.bin`: 359 KB for 208 stages |

## Decision drivers

- The first launch is no slower than the second.
- A table that is out of date costs time and no picture.
- An engine built on Linux for Windows has the table too: no step of the build needs FXC.
- Who changes a shader on Linux can write the table there.

## Considered options

1. Leave the first launch to the compiler, and start it earlier or on more threads.
2. Draw the first frame on the processor while the shaders compile, as Hayai and Rune do.
3. Compile the shaders in the build script, as GPUI does.
4. Keep bytecode in the repository, found by the name of a shader, as Rune does.
5. Keep bytecode in the repository, found by the key of ADR-0519 §1.

## Decision

Chosen: option 5.

### §1. The table is asked before what is kept between runs

`ShippedBytecode` is a table of stages by the key of ADR-0519 §1: a hash of the whole text the compiler would be given,
the entry point and the profile. `Bytecode` asks it first, then what an earlier run left, then the compiler. So:

- a stage whose text has changed is not in the table, and is compiled as before. No version is compared, and no stale
  entry can answer for a shader it was not made from;
- an application's own programs, which are not in the table, are kept between runs as ADR-0519 §4 says, and what is stored
  holds nothing but them;
- bytecode the device refuses leaves the pipeline to wgpu, as with any other (ADR-0519 §3).

### §2. The table is compressed in blocks, and inflated as pipelines are built

`shipped.bin` holds blocks of up to 128 KiB of code, each one zlib stream. The stages of the likely list (ADR-0513 §4)
have blocks of their own, the first. A block is inflated as the first of its stages is asked for. When the warm-up has
built every order, what is inflated goes with what naga read of the shaders, and a later pipeline inflates its block
again. A block stays with a stage the device refused, or one a pipeline is being created from and may still be
refused, so that the refusal holds for the run.

Reading the heads of 18 blocks takes 13 µs, inflating the first 0.35 ms and all 5.3 ms (192 stages, one core of a cloud
machine, 2027-01-02).

### §3. One test holds the table to the shaders, and writes it

`every_shader_of_the_engine_is_shipped_as_bytecode` has a context on wgpu's no-op device build every pipeline of a window,
in a format that clamps its colours and in one of half floats,
and hears each stage it asks for. On every system it fails where a stage has no entry, or an entry no stage. On Windows,
or under Wine, with `FLUI_BLESS=1` it compiles the stages and writes the file. `tools/shipped-bytecode.sh` runs it so,
in 20 s once the test is built.

A change to a shader, and an update of naga or wgpu that writes other HLSL, therefore carries a new `shipped.bin`. Two
branches that both change a shader conflict in the file: whoever merges second writes it again.

### Failure paths

- *The table is out of date in a build of a fork or a branch.* The stages that changed are compiled.
- *The table is malformed.* No stage is found in it, a warning is logged, and everything is compiled.
- *The application gives the context no storage.* The context takes no bytecode at all (ADR-0519 §3), shipped or not, and
  wgpu compiles.
- *The device refuses a shipped stage.* wgpu compiles the text, in this run and in each later one: the table is asked
  first, so neither the system's compiler nor what is kept between runs is tried for that stage.
- *Two threads need stages of one block.* One inflates it, and the other waits for that block alone.

### Consequences

- Good, because the first launch waits for no compile of the engine's shaders, which for a first frame with a
  gradient, a rounded clip and a circle took 180 ms of 196 where the driver had seen them (ADR-0519, More information).
- Good, because the cores are the application's own in the first seconds.
- Good, because an update of an application that changes the engine's shaders compiles nothing either.
- Bad, because the repository holds a file made from its own sources, and each change to a shader writes it anew.
- Bad, because the driver still compiles what it has never seen: 160 to 250 ms for each new root signature on Intel's
  ([gaps](../gaps.md#a-frame-can-still-build-a-pipeline)).
- Neutral, because the bytecode is of one version of FXC, and the system's may be another. Each writes shader model 5.1,
  which every driver of Direct3D 12 takes.

### Confirmation

- The tests the targets name. The one on Direct3D 12 is in `gpu_context/bytecode_tests.rs`, compiled on Windows alone, and
  runs with the nightly Windows suites.
- `a_shipped_stage_is_neither_compiled_nor_saved`,
  `a_shipped_block_is_inflated_while_pipelines_are_built_and_keeps_a_refusal` and
  `a_group_of_many_stages_is_cut_into_blocks` in `device/bytecode/tests.rs`, on every system.
- The time of a real first launch on Windows has not been measured.

## Pros and cons of the options

### 1. Start the compiler earlier

- Good, because nothing is shipped.
- Bad, because one stage is one thread's, and the longest takes 0.3 s on the machine above whatever the number of cores.

### 2. The first frame on the processor

Hayai draws its first frame with a software renderer of some 5000 lines while Vulkan gets ready on another thread, and
Rune has one in `rune-cpu-boot`.

- Good, because the frame waits for no device and no driver either.
- Bad, because a second renderer draws every primitive once more, and each difference from the first is seen as the
  page changes hands.
- Bad, because the shaders are still compiled, seconds of every core, as the user starts to work.

It stays open for what is left after this record: the device and the driver.

### 3. Compile in the build script

- Good, because the repository holds no generated file.
- Bad, because FXC runs on Windows, and FLUI's Windows build is made on Linux too.
- Bad, because the text follows from layouts and constants a running engine puts together (ADR-0519 §2), so the build would
  have to run the engine it builds.

### 4. By the name of a shader

Rune's repository holds 1.5 MB of bytecode for its shaders, uncompressed, and a script that writes it or checks it.

- Good, because nothing has to write HLSL to find the code: the engine writes every stage's at each launch, 0.55 s of
  processor time for a window.
- Bad, because a file that is out of date draws with the wrong shader, which only the check tells.
- Bad, because a name has to say everything the code depends on: the constants, the layout's registers, the number of
  samples.

### 5. By the key of the text

- Good, because a wrong answer is not possible, and one test on any system tells of a missing one.
- Good, because nothing new decides what a stage is: the seam, its failure paths and its tests are ADR-0519's.
- Bad, because of the HLSL written at each launch, as before.

## More information

- Sizes for the 184 stages of an ordinary window, without the stripes of an LCD display and half floats: 1.96 MB as FXC writes them; 484 KB with each stage
  compressed alone; 304 KB in blocks of 128 KiB; 286 KB as one stream.
- When to revisit: wgpu takes DXIL from the engine on every adapter FLUI supports, or keeps a cache of its own for
  Direct3D 12 (ADR-0519, option 4).
