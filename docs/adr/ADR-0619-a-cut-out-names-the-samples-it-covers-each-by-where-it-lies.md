# ADR-0619: A cut-out names the samples it covers, each by where it lies

- **Status:** Implemented (2026-12-30)
- **Date:** 2026-12-30
- **Supersedes:** [ADR-0583](ADR-0583-a-material-states-how-its-alpha-is-read-and-a-cut-out-settles-its-depth-before-it-is-shaded.md)
  §2 only for how the depth of a cut-out becomes samples, and
  [ADR-0585](ADR-0585-the-levels-of-a-cut-outs-texture-hold-how-much-of-it-is-there.md) §3 only for the same
- **Sources:** WebGPU, `gpuweb/gpuweb@375fd01398683db48c8b2fadab482d0abce0a9d9` `spec/index.bs:16985-17000`
  ("Alpha to Coverage") and `17012-17029` ("Sample Masking")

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

Chosen: option 4, with option 1 on OpenGL.

### §1 A sample is covered by its own threshold

`cutoutSamples` answers one for each of the four samples that is covered. A sample is where the share of the pixel is
at least its threshold:

```wgsl
let edge = vec4<f32>(0.5) - (across * there.inward.x + down * there.inward.y);
let spread = (vec4<f32>(1.0, 2.0, 3.0, 4.0) - orderedShare(in.clip_pos.xy)) * 0.25;
return select(vec4<f32>(0.0), vec4<f32>(1.0), vec4<f32>(there.share) >= mix(edge, spread, texel.past));
```

At the first level of the texture the threshold is `edge`: `inward` is the way the alpha grows, one long, and
`across` and `down` are where WebGPU puts the four samples. The share grows by one over a pixel that way, so this
asks whether the alpha at the sample is the cutoff. No sample lies further than 0.4 of a pixel from the middle, so an
empty texel still covers none and a full one all.

Past the first level the alpha is a share and has no edge (ADR-0585), so the threshold is `spread`: as many samples as
the share is, the rest given to that part of the pixels.

### §2 The depth is drawn by a mask, on OpenGL by an alpha

`fs_cutout_depth` answers the samples as `sample_mask`, and its pipeline has alpha to coverage off.
`fs_cutout_depth_by_alpha` answers their number as an alpha, and is used where the backend is OpenGL, WebGL2
included. A desktop's OpenGL has `gl_SampleMask`, and takes the path of WebGL2 so that a machine without a browser
can test it.

The light is drawn as before (ADR-0583 §2), where the depth is equal and a sample is covered.

### Consequences

- Good, because the samples of a cut-out are the same on Vulkan, Metal, Direct3D 12 and WebGPU.
- Good, because two cut-outs that part a pixel along one edge cover all of it.
- Bad, because there are two entry points for one depth, and OpenGL has the faults named above.
- Neutral, because an edge that is neither upright nor level crosses other samples than before: a pixel is covered
  by a step of a quarter all the same.

### Confirmation

- `scene3d_cutout_readback`: `cut_outs_that_meet_at_an_edge_leave_no_gap`,
  `a_cut_out_ends_where_its_alpha_meets_the_cutoff`, `a_texel_is_there_or_not`,
  `a_cut_out_keeps_its_area_as_it_goes_away`. All but the first run on OpenGL too.
- That it cures the phone is reasoned from the measured half and is not measured: `docs/gaps.md` has the run owed.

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
