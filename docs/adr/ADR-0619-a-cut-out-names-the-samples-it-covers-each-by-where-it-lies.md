# ADR-0619: A cut-out names the samples it covers, each by where it lies

- **Status:** Implemented (2026-12-30)
- **Date:** 2026-12-30
- **Revised:** 2026-12-30: §1 asks for the derivatives of each pixel and lets a cut-out reach past its edge, for two
  gaps an Adreno showed; 2026-12-31: §2 has no mask through Vulkan on an Intel under Windows, whose driver fails on it
- **Supersedes:** [ADR-0583](ADR-0583-a-material-states-how-its-alpha-is-read-and-a-cut-out-settles-its-depth-before-it-is-shaded.md)
  §2 only for how the depth of a cut-out becomes samples, and
  [ADR-0585](ADR-0585-the-levels-of-a-cut-outs-texture-hold-how-much-of-it-is-there.md) §3 only for the same
- **Sources:** WebGPU, `gpuweb/gpuweb@375fd01398683db48c8b2fadab482d0abce0a9d9` `spec/index.bs:16985-17000`
  ("Alpha to Coverage"), `16563-16566` (where the four samples lie) and `17012-17029` ("Sample Masking")

## Context and problem statement

At four samples the depth of a cut-out was drawn with alpha to coverage on: the shader answered a share, and the
device turned it into samples. On a phone with an Adreno a far plant kept half of its area: of leaves that cover a
tenth of the view, 0.046 was drawn. The alpha there was a whole number of the four samples, 0.25 for one, which a
device that rounds gives one sample. WebGPU promises less: "The algorithm of producing the extra mask is
platform-dependent and can vary for different pixels", and "Not all platforms guarantee that the number of bits
set to 1 in the mask monotonically increases as alpha increases for a given pixel."

Where two cut-outs meet along an edge there was a second fault, on every device. Each covers half of a pixel the
edge crosses, a share says how many samples and not which, so both took the same two and what is behind them
showed through the other two. Which samples does a cut-out cover, and who says so?

## Decision drivers

- One picture on every device that lets a shader say it.
- Along an edge a cut-out is as good as geometry, whose neighbours leave no gap.
- WebGL2, whose shaders have no `gl_SampleMask`, still draws smooth edges.
- No draw more, no texture read more, no byte of an instance more.

## Considered options

1. The device turns the alpha into samples, as before.
2. The alpha is moved by a part of a sample, to where most devices agree.
3. The shader writes `sample_mask` with as many samples as the share says.
4. The shader writes `sample_mask`, and compares each sample where it lies.
5. The depth is shaded at every sample, each reading the texture for itself.

## Decision

Chosen: option 4, with option 1 on OpenGL and through Vulkan on an Intel under Windows.

### §1 A sample is covered by its own threshold

`cutoutSamples` answers for each of the four samples whether it is covered: it is where the share of the pixel
reaches the threshold of the sample.

```wgsl
let edge = vec4<f32>(0.5) - along;
let spread = (vec4<f32>(1.0, 2.0, 3.0, 4.0) - orderedShare(in.clip_pos.xy)) * 0.25;
let threshold = mix(edge, spread, texel.past);
let share = there.share + CUTOUT_REACH * (1.0 - texel.past);
let reached = vec4<f32>(share) >= select(threshold, 1.0 - threshold, is_other);
```

At the first level of the texture the threshold is `edge`: `along` is how far a sample lies from the middle of the
pixel the way the alpha grows. The share grows by one over a pixel that way, so this asks whether the alpha is the
cutoff at the place of the sample. Where the ramp ends early, since the alpha jumps to nothing or to a full texel
(ADR-0583 §2), the alpha is taken to change by no more than the ramp: no sample lies further than 0.4 of a pixel
from the middle, so an empty texel covers none and a full one all.

The way the alpha grows is asked for with `dpdxFine` and `dpdyFine`. A plain `dpdx` may answer one row of the four
pixels a device shades together for both of them, and where the edge crosses only the other row that answer is
nothing: neither of two surfaces that part the pixel knows its side, and both take the same samples. WebGL2 has only
the plain ones.

At the first level a cut-out takes a sample up to `CUTOUT_REACH`, 1/32 of a pixel, past its edge. The place of a
mesh's side and that of a texel are each rounded to about 1/256, by rules of their own, so a sample that lies closer
to the line than that could be missed by both. Where both take it the nearer surface is seen, or the one whose light
is drawn last.

Past the first level the alpha is a share and has no edge (ADR-0585), so the threshold is `spread`: as many samples as
the share is, the rest given to that part of the pixels. Between the two levels the thresholds go from the one to the
other; a flat share is drawn with more contrast there, a low one with less of it and a high one with more.
There a cut-out takes `CUTOUT_FAR_REACH`, 1/256 of a pixel, more than its share: a sampler rounds the shares of two
surfaces each for itself, and a threshold between them was reached by neither (10 pixels on a GeForce RTX 3070 Ti).
The lowest threshold is 1/128, so an empty texel covers nothing.

An edge seen from its other side has the way the alpha grows turned round, and a share of one less this one.
`is_other` picks one side of each line, and there the thresholds are one less those of the other. So of two surfaces
that part a pixel each sample goes to the one or to the other, at every level.
Where the alpha of both is the same all over the pixel there is no side to tell, and both take the same samples.

### §2 The depth is drawn by a mask, and by an alpha where the driver takes none

`fs_cutout_depth` answers the samples as `sample_mask`, and its pipeline has alpha to coverage off.
`fs_cutout_depth_by_alpha` answers their number as an alpha, and is used where the backend is OpenGL, WebGL2
included. A desktop's OpenGL has `gl_SampleMask`, and takes the path of WebGL2 so that a machine without a browser
can test it.

So does Intel's driver for Windows through Vulkan. Vulkan has the mask as an array of numbers, naga 31.0.1 writes a single one
(`VUID-SampleMask-SampleMask-04359`; `spirv-val` refuses the module), and that driver ends the program as it builds the pipeline, with
no error to catch. On that card Direct3D 12 draws the mask. The drivers of NVIDIA and Adreno and those of Mesa take the module as it is.
The exception goes when naga writes the array.

The light is drawn as before (ADR-0583 §2), where the depth is equal and a sample is covered.

### Consequences

- Good, because the samples of a cut-out are the same on Vulkan, Metal, Direct3D 12 and WebGPU.
- Good, because two cut-outs that part a pixel along one edge cover all of it, near and far, and from near so do a
  cut-out and a solid mesh.
- Bad, because two cut-outs of a flat share that meet far away take the same samples of a pixel both cross.
- Bad, because from afar a cut-out beside a solid mesh may still leave a sample to what is behind them.
- Bad, because there are two entry points for one depth, and OpenGL and an Intel card under Windows through Vulkan have
  the faults named above.
- Neutral, because an edge that is neither upright nor level crosses other samples than before: a pixel is covered
  by a step of a quarter all the same.

### Confirmation

- `scene3d_cutout_readback`: `cut_outs_that_meet_at_an_edge_leave_no_gap`, `a_cut_out_and_a_solid_edge_leave_no_gap`,
  `a_cut_out_ends_where_its_alpha_meets_the_cutoff`, `a_texel_is_there_or_not`,
  `a_cut_out_keeps_its_area_as_it_goes_away`. All but the first two run on OpenGL too.
- All of `scene3d_cutout_readback` passes on a Galaxy S21 (Adreno, Vulkan, 2026-12-30). Without the derivatives of each
  pixel and the reach of §1 two of its tests found gaps there in 79 pixels.
- All of it passes on a GeForce RTX 3070 Ti through Vulkan and Direct3D 12 (2026-12-31).

## Pros and cons of the options

### 1. Alpha to coverage

- Good, because it is one entry point on every backend.
- Bad, because both faults are its own.

### 2. A moved alpha

- Good, because it is one constant.
- Bad, because it is a guess at rules nobody states, and a device that spreads by place loses or gains all the same.

### 3. A mask by number

- Good, because the area is right on every device.
- Bad, because two cut-outs along one edge take the same samples, as with an alpha.

### 5. Shading at every sample

- Good, because each sample reads the alpha where it lies, inside a texel too.
- Bad, because it reads the texture four times as often, five reads each.
- Bad, because WebGL2 has none of it either.
