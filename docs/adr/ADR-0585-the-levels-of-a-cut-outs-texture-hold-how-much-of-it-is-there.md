# ADR-0585: The levels of a cut-out's texture hold how much of it is there

- **Status:** Implemented (2026-12-29)
- **Date:** 2026-12-29
- **Revised:** 2026-12-30: the vertices of a mesh have a part in the alpha (ADR-0607); the shader names the samples of a
  cut-out (ADR-0619); §2 has the size of the texture from the vertex stage.
- **Superseded-by:** [ADR-0619](ADR-0619-a-cut-out-names-the-samples-it-covers-each-by-where-it-lies.md) §1 and §2 only for how a share becomes samples
- **Supersedes:** [ADR-0583](ADR-0583-a-material-states-how-its-alpha-is-read-and-a-cut-out-settles-its-depth-before-it-is-shaded.md)
  §2 only for what is covered where a texture is read past its first level
- **Related:** [ADR-0501](ADR-0501-an-image-is-premultiplied-as-it-is-uploaded-and-the-sampler-reads-the-levels-and-texels-the-host-names.md)
  (the texels and the levels of an image),
  [ADR-0513](ADR-0513-a-pipeline-is-built-once-a-device-by-whoever-needs-it-first-and-found-in-one-table.md)
  (pipelines built ahead)
- **Sources:** Ignacio Castaño, "Computing Alpha Mipmaps", 2010 (`the-witness.net/news/2010/09/computing-alpha-mipmaps`);
  Cem Yuksel, "Alpha Distribution for Alpha Testing", I3D 2018 (`cemyuksel.com/research/alphadistribution`,
  the abstract); Unity, `TextureImporter.mipMapsPreserveCoverage`

## Context and problem statement

A cut-out is there where its alpha reaches a cutoff. The levels of its texture held the mean of that
alpha, and the mean of many leaves and gaps lies on one side of the cutoff everywhere: a plant whose
leaves cover less than half of it was gone once a pixel held a few of its leaves, and a dense one filled
its gaps. The mean of the colours also took in texels that are not there. How does a cut-out keep the
area and the colour it has from near when it is far away?

## Decision drivers

- The area shown is that of the texels that are there, at every distance and every cutoff.
- No step where the texture passes from one level to the next, in a still picture and in a moving one.
- The edge from near stays as ADR-0583 draws it.
- No search on the CPU for each image, and no draw and no texture for a scene without a cut-out.
- The same picture on every backend, WebGL2 included.

## Considered options

1. Scale the alpha of each level until as many of its texels pass the cutoff as of the first.
2. Rewrite the alpha of each level by error diffusion, so that the share that passes is right.
3. Read the first level alone.
4. The levels hold the share of the texels that are there, and the shader reads it as coverage.

## Decision

Chosen: option 4.

### §1 A level is averaged from what is there

The texture of a cut-out is one for each image and cutoff (`TextureKey::cutout`). Its first level is the
image's. The next is drawn by `fs_covered`, or by `fs_straight_covered` from colours that are not
multiplied by their alpha: a texel whose alpha is below the cutoff counts as nothing, any
other as whole, so the alpha of the level is the share of its area that is there, and its colour is the
mean of the colours that are there, multiplied by that share. The levels after it are means of the one
before (`mipmap_downsample.wgsl`). They are premultiplied in an image of half floats too, whose first
level is not, so a gap has no colour to give.

The cutoff is the least of the 255 steps of alpha that reaches the material's cutoff under its base alpha,
which is exact for an image of eight bits and within a step for one of half floats. So an image has at
most 255 such textures, and materials that cut at the same texels share one. A cutoff of zero has none,
for every texel is there, and neither has one above the base alpha, for none is.

### §2 The shader names the level it reads, and goes from the one reading to the other

What an alpha means depends on the level it is of, and WGSL does not say which one a sampler reads: an
anisotropic one takes a finer level on a surface that turns away, and how fine is the device's choice. So
`cutoutTexel` names the level. It reads two places along a pixel that is longer than wide on the texture,
each of the level of half its length or of its width. How many texels long a pixel is takes the size of the texture,
which the vertex stage hands over: asked for in a fragment stage as long as `fs_cutout`, the compiler of an Adreno
(Galaxy S21) answers with next to nothing, and every pixel was read as near. The first level is read apart from the others, and
`past`, from nothing to one, says how far beyond it the pixel is.

The coverage of a pixel is then one ramp about a middle:

```wgsl
let cutoff = mix(in.factors.z, 0.5 * whole, texel.past);
let narrow = 2.0 * min(cutoff, max(whole - cutoff, 0.0)) + vertex_change;
let ramp = mix(min(change, narrow), whole, texel.past);
let share = clamp((alpha - cutoff) / ramp + 0.5, 0.0, 1.0);
```

`whole` is the alpha of a full texel and `vertex_change` how much the vertices change it in a pixel (ADR-0607 §3).
Where `past` is nothing this is the edge of ADR-0583. Where it is
one, it is the alpha itself over `whole`, which is the share of the pixel that is there, but where the vertices take
`whole` below the cutoff of the material. From a cutoff of nothing on, all of the surface is there.

### §3 The shader says how many samples a share is

A share that is not a whole number of samples would be lost or doubled if it were rounded, so from the second level on
a pixel has `floor(4 * share + t)` samples, where `t` is one of sixteen thresholds by the place of the pixel in a
square of four. Of a wide surface of which a tenth is there, a tenth of the samples is. ADR-0619 says which samples
they are, and how WebGL2 is told their number.

At one sample a pixel is covered or not. Its share is compared with one half at the first level, which is
the cutoff, and past it with the same thresholds.

### Consequences

- Good, because leaves that cover a tenth of an image cover a tenth of the view from near and from a
  distance where a pixel holds a whole leaf, on every device whose
  samples the shader names (ADR-0619).
- Good, because a far leaf has the colour of leaves, not that of the texels between them.
- Bad, because an image that is a cut-out and is also drawn otherwise has two textures, and one more for
  each cutoff, one without a transparent texel included: the key is made before the texels are read.
- Bad, because a cutoff or a base alpha that moves makes a texture a step, each an upload of the whole
  image. A material that fades is `Blend`; a cut-out that dissolves is an entry of `docs/gaps.md`.
- Bad, because a surface that turns away by more than 60 degrees is softer than the sampler alone would
  draw it, and a pixel of a cut-out reads its base colour five times.
- Bad, because the thresholds show as a pattern of four pixels on a far plant, faint at four samples.
- Bad, because a `KTX2` image brings levels of its own, a live 2D surface has those of a surface, and an
  image past the side of a texture is reduced on its way there: all three are compared with the cutoff at
  every level, as before. `docs/gaps.md` says so.
- Bad, because a surface at the very depth of a cut-out shows only in the pixels it covers no sample of.
- Neutral, because the two pipelines that draw the levels are built ahead with those of other images
  (ADR-0513), in an application without a cut-out too. They compile no shader of their own.

### Confirmation

- `scene3d_cutout_readback`: `a_cut_out_keeps_its_area_as_it_goes_away` (a tenth, three tenths and seven
  tenths, by a low and a high cutoff, at 1 to 16 texels a pixel, at one and four samples),
  `a_cut_out_that_turns_away_keeps_its_area`, `a_far_cut_out_shows_a_surface_at_the_same_depth`,
  `a_far_cut_out_has_the_colour_of_what_is_there` (eight bits
  and half floats), `each_material_cuts_an_image_by_its_own_cutoff`.
- `mipmap_readback::a_generated_level_is_the_area_mean_of_the_one_before`, whose cut-outs have odd sides
  and sides in whole cells.
- `warm_up_tests::a_warmed_formats_first_frame_through_every_cache_builds_no_pipeline`.

## Pros and cons of the options

### 1. Scale the alpha of each level

- Good, because the shader is the same at every level, and Unity ships it (`mipMapsPreserveCoverage`).
- Bad, because the area of a level is right only over the whole image: a dense part takes from a sparse
  one, and a level of a few texels passes or does not.
- Bad, because the scale is searched for in the histogram of each level: a read of every texel on the CPU,
  or a compute pass WebGL2 lacks.

### 2. Alpha distribution

- Good, because each part of the image keeps its own share, and the shader is the same.
- Bad, because the diffusion goes from texel to texel in order, on the CPU, for each level.
- Bad, because the levels are noise with a grain of a texel, which the filter between texels and between
  levels averages again.

### 3. The first level alone

- Good, because it costs no texture, and the shadow does so (ADR-0583 §3).
- Bad, because each pixel shows one of the many texels it holds: a regular grille becomes stripes, and a
  plant that moves sparkles.

### 4. The share

- Good, because the mean of shares is the share of the whole at every level, so area needs no search.
- Good, because the levels are drawn by the pass that draws those of any image.
- Bad, because the alpha of the first level and that of the others mean different things, and the shader
  has to know which it reads.
