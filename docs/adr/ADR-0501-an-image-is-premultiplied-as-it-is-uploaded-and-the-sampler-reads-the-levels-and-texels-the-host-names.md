# ADR-0501: An image is premultiplied as it is uploaded, and the sampler reads the levels and texels the host names

- **Status:** Accepted (2026-12-23)
- **Date:** 2026-12-23
- **Revised:** 2026-12-24: the two routes' pipelines are placed in the warm-up's lists (ADR-0513 §4), where a
  first set and a worker's list held them.
- **Revised:** 2026-12-29: §1 and §6 state what a fragment program reads as ADR-0564 has it.
- **Revised:** 2026-12-29: §4 states which filters are a colour of the draw and what binds the others.
- **Supersedes:** [ADR-0457](ADR-0457-high-quality-images-use-mitchell-bicubic-textured-meshes-use-u32-indices-and-oversized-images-tile.md)
  for the taps an image draw and an image shader load one by one (option 2, §1), the colour filter on
  each (option 2, §1) and the anisotropic image sampler with its target (option 5, §1);
  [ADR-0115](ADR-0115-image-source-affine-paint-boundary.md) for the colour filter of each texel before
  it is interpolated and for how an image draw reads its texels;
  [ADR-0194](ADR-0194-continuous-color-and-opacity.md) for the image filter on each straight texel,
  before it is interpolated;
  [ADR-0477](ADR-0477-an-hdr-image-is-scene-referred-in-the-working-target-and-a-gain-map-is-weighted-by-its-windows-headroom-where-the-image-is-sampled.md)
  §2 only for a range applied to each texel before it is filtered, in an image draw and an image shader
- **Superseded-by:** [ADR-0564](ADR-0564-a-fragment-programs-image-is-tiled-by-the-sampler-and-read-at-the-footprint-it-names.md)
  §6 only for its last point (a program's image weighed texel by texel) and §1 only for a program's image
  read as given at every quality
- **Related:** [ADR-0456](ADR-0456-off-frame-pipeline-warmup-folds-dual-source-blends-and-retains-precompiled-programs.md) (the pipelines a process builds at its start)
- **Revised:** 2026-12-23 (§6, and with it §1, §3, §4, Consequences and Confirmation: the image shader reads
  its image through the sampler too, where it weighed its texels one by one)
- **Revised:** 2026-12-24 (§7, and with it §2, §6, Consequences and Confirmation: small images drawn at
  `Medium` and `High` share an atlas page that has their levels, where each took a texture of its own; and
  a chained texture lies in whole cells and an odd side of a generated level is averaged by area, §2)
- **Revised:** 2026-12-25 (§1, and with it option 1, Consequences and Confirmation: the texels of a `KTX2`
  image are premultiplied too, and its blocks say whether it is opaque)
- **Revised:** 2026-12-29 (§1, and with it Consequences and Confirmation: a 3D card's image and a material's
  base colour are premultiplied too, where they were read as given)
- **Sources:** `crates/flui-engine/src/resources/texture_cache.rs` (`TextureKey`, `TexelAlpha`),
  `crates/flui-engine/src/record/texel_read.rs` (`TexelRead`),
  `crates/flui-engine/src/shaders/{texture_image,texture_sampled,texture_walked,image_shader}.wgsl`;
  `flutter/flutter@44a626f4f0027bc38a46dc68aed5964b05a83c18` and
  `google/skia@b88b661b7fca3a45cf6d5d684d1259939eca1c71`, cited in More information

## Context and problem statement

An image kept straight alpha on the GPU, and straight colour cannot be interpolated: a transparent
texel would lend its colour to an opaque neighbour. So every image draw loaded its texels one by one,
premultiplied each and weighed them in the shader.

| Fact | What it cost |
|---|---|
| A photograph, a cover or an icon was read texel by texel | 4 loads a pixel at `Low`, up to 32 at `Medium`, 16 at `High` where it magnifies |
| Each pixel derived its footprint, its level and the points along it again, although the map from pixels to texels is affine and one answer serves the whole draw | derivatives, square roots and logarithms at every pixel |
| A chain's levels read from a crop stopped where the shader's estimate said a neighbour begins, which holds only for sides a power of two halves | a crop of an image of 509 texels took a share of the texel beside it |
| Each quality had loops of its own, and each loop held the image's range and the colour filter | the two pipelines of a filtered image took the Direct3D 12 compiler 10 of the 22 s in which a process builds its 343 pipelines, at every start |
| An image with a range (ADR-0477) passed each texel through it | a photograph with a gain map took 4 to 32 decodings, map reads, powers and encodings a pixel |
| A filtered image draw filtered each texel, a filter layer over the same image the pixel it had drawn | two pictures of one request |
| The image sampler asked for 4x anisotropy, and no read of an image let the sampler choose a level | a sampler, its binding and two tests that changed no pixel |

How does an image draw read its texels, and where do an image's range and a colour filter apply?

Targets, each held by a test in Confirmation unless it says otherwise:

| Target | Bar |
|---|---|
| What the sampler reads beside the same picture walked texel by texel | within 3 codes at every quality, whole and cropped, magnified, minified, turned and stretched, opaque and translucent |
| The images the sampler reads | every image but a translucent one of half floats or of blocks the device samples, with a range or without |
| An image at its own size | its own texels, exactly, whole and cropped |
| A crop, a sprite, a nine-slice part or an atlas slot beside its neighbours | no share of a neighbour's texel, at any scale and any side, on both routes, in a chain the engine generates |
| A filtered image beside the image under a layer of the same filter | within 2.5 codes at every quality |
| A gain between two texels | the metadata's formula over the interpolated colour and the interpolated map, within 0.01 of the encoded range |
| GPU time of a window of images the sampler reads, and the time the Direct3D 12 compiler takes over the image pipelines | no scene slower than before; measured on hardware, not gated (Consequences) |

## Decision drivers

- **The common image is the fast one:** bytes from a decoder, translucent or not.
- **One picture for one request**, whichever route draws it (`AGENTS.md`, recurring defect 7).
- **What is the same for a whole draw is worked out once,** on the host, in `f64`, where a unit test
  reads it.
- **A shader's size is a start's time** on Direct3D 12, whose compiler takes it on one thread: at an
  application's first launch, and at every launch before ADR-0519 kept the result.

## Considered options

1. An image premultiplied as it is uploaded and read by the sampler; translucent half floats, and blocks
   that hold a translucent texel, walked texel by texel.
2. Straight texels kept, the sampler for an opaque image alone and the walk for any other.
3. The colour of transparent texels bled from their neighbours, straight texels interpolated.
4. The image premultiplied by its decoder.
5. `textureSampleGrad` with an anisotropic sampler.
6. The level and the points worked out at each pixel.
7. The range and the colour filter on each texel.

## Decision

Chosen: option 1, with the level and the points worked out once a draw on the host, and the range and
the filter on the interpolated sample, because the images an application draws then cost one fetch a
pixel and every picture is still the one the walk draws.

### §1. What a texture holds

- `TexelAlpha` says it for each texture: `Opaque`, `Premultiplied` or `Straight`. The upload reads the
  bytes once: an image whose every texel is opaque is uploaded as it is, one of `RGBA8` texels is
  premultiplied in the copies it uploads, a tile and a mip chain with it (`mipmap_downsample.wgsl`
  halves premultiplied texels as they are and straight ones weighed by their alpha). The scan runs over
  the whole image where the upload does, in the frame that first draws the image. Texels that are
  premultiplied, and the tiles of a tiled image, are made and written by bands of 256 KB
  (`write_in_bands`), so beside the image and the queue's own copy of it no third is held; bands of 4 MB
  took a quarter longer on a Core i9-13900K, as one copy of the whole image had. Any other image goes to
  the queue in one piece. One packed into the atlas is copied whole, at most 256 KB.
- A `KTX2` image whose texels reach the upload as `RGBA8`, plain or decoded from blocks, is premultiplied
  the same way, a level at a time.
- A translucent image of wide-gamut half floats stays straight. Multiplied on the processor by vectors, one
  of a megapixel took 2 ms more to upload on a Core i9-13900K, so a first frame with 24 of them 124 ms in
  place of 77, and gave back 1.3 µs a frame on an RTX 3070 Ti and 88 on a UHD 770.
- Blocks the device samples cannot be multiplied: a translucent image of them stays straight.
  `Ktx2Image::is_opaque` says which are, from the blocks alone and once, as the container is parsed:
  `BC7`, `BC3`, `BC1` RGBA, `ETC2` RGBA and `ASTC` blocks each say whether a texel of theirs lets light
  through, and an answer that would take a whole decoder is "translucent", so a wrong one costs time and
  no picture. An opaque photograph in any of them is read by the sampler.
- A 3D card's image and a material's base colour are read through the sampler too, from the texture an
  image shader tiles (`TextureKey::standalone`), so the edge of an image in a scene takes nothing from its
  transparent texels. One that stays straight, of half floats or of blocks, is interpolated there as it is:
  the 3D shaders have no walk.
- A reader of other data than a colour (a slot of a fragment program at `FilterQuality::None`, a material's
  data maps), or of a colour seen where its alpha is zero (a base colour under `AlphaMode::Opaque`, ADR-0583 §1),
  asks for `TextureKey::as_given`, which is never premultiplied. The key
  says which of the two an entry is, so an image used both ways has two entries, but for a `KTX2` image that
  is opaque or whose blocks the device samples, which has one.
- `CachedTexture::route` answers `TexelRoute::Sampled` for opaque and premultiplied texels and
  `TexelRoute::Walked` for straight ones. The route is part of the pipeline's key, so a batch breaks
  where it changes and neither shader carries the other's code. The likely list of the warm-up holds the
  sampled route, and the walked one is near the head of the rest (ADR-0513 §4).

### §2. The host names what a draw reads

- `TexelRead::new` takes the draw's `ImageSampling` (its quality over the levels its texture has), its
  `Footprint` (the step in texels from a pixel to the next, along a row and down a column) and its
  `TexelWindow` (the whole texels of the source rectangle), and answers the instance's read: the kernel,
  up to four points along the longer axis, one level or two with the share of the second, and for each
  level the first and the last texel centre a point may take.
- A texel of a generated level is the mean of the texels it covers in the one before, each weighed by the
  part of it that lies under the new texel: two along an even side, three along an odd one, whose next
  level has a texel for a little more than two (`mipmap_downsample.wgsl`). Two taps there leave a part of
  the texels out.
- A decoded image without a range that a draw reads with a chain takes a texture whose sides are whole
  cells of 16 texels, its last column and row repeated over the rest, as on a page of levels (§7): its
  first four levels lie on whole texels of level zero, so a sprite whose sides and place are even keeps
  its last column at a half. In a sheet of 255 texels each texel of the next level would cover 2.008,
  the last one of a sprite a sliver of its neighbour, and the read, which takes nothing from a neighbour,
  would leave the sprite's last column out. An image with a range (its gain map is mapped over the whole
  texture), an image shader (a sampler that wraps would read the repeats) and a 3D material keep the
  image's own sides, and with them the levels above. So does a side whose cells pass the device's limit.
  The chain has as many levels as the image's own sides give, since each is a pass.
- The repeats weigh nothing in a level: a texel that lies partly under them is the mean of the image's
  part of it, and one wholly under them repeats the last of the image's. Averaged in, they would widen a
  line along the edge with every level, and an image of 1080 texels shown at 48 pixels would have it five
  times as bright (`a_line_along_the_edge_of_an_image_keeps_its_light`). The vertex index of the
  downsampler's draw carries how many there are, so it needs no uniform buffer.
  The sampler takes that partly filled texel for a whole one, so where the side is no multiple of 16 a line
  along the edge can still show at 0.2 to 1.5 of its light at some scales; the texels inside are exact.
- `TexelWindow::halved` gives the texels of the next level that are averaged from the window's alone, by
  the downsampler's own arithmetic, whatever the side. The read stops at the last level that holds at
  least three quarters of the source's span there and a whole texel, or two texels, or all of the source,
  along both axes: with fewer, one texel would be stretched over the whole draw. The texels that repeat an
  edge (§7) may be read and do not count.
- Two reads are outside that rule: the levels of a `KTX2` image, whose author's filter may have reached
  past the crop, and a gain map, which is interpolated at the texel's place by a bilinear read of its
  own.
- An image at one texel a pixel or larger reads level zero at one point, and `FilterQuality::High` takes
  the Mitchell cubic of ADR-0457 where the draw magnifies along both axes.

### §3. Two shaders over one read

- `texture_image.wgsl` reads the levels and the points, passes their mean through the image's range and
  the filter, applies the tint, and decides nothing.
- `texture_sampled.wgsl` fetches each level at its own clamp. `FilterQuality::None` fetches at the
  texel's centre. The cubic takes nine fetches for its sixteen texels: along each axis the two middle
  weights are positive, so one fetch between the two texels weighs both. On both routes its overshoot
  stops at `0..=1` or, where the texels it weighs hold colours past that, at the furthest of them: the
  range reads the sum, and a highlight cut to white before it would lose its hue.
- `texture_walked.wgsl` loads the texels of a kernel, premultiplies each and weighs them.

### §4. The range and the colour filter read the sample

- An image's range (ADR-0477 §2) applies to the mean of the points, its alpha divided out: the gain map
  is interpolated at the same points, at the level of its own nearest the one the colour was read at,
  and the metadata's formula runs once a pixel; an HDR colour on a window with no headroom is scaled by
  the peak of the sample. The 3D shaders apply it so already, and the image shader does (§6).
- A `KTX2` image still takes no range (ADR-0477 §1). The reason given there, that a gain acts on a
  texel's own pixels before they are filtered, holds for no shader any more, so one could be given.
- `filterSampledImage` divides the alpha out of the interpolated sample, runs the filter and
  premultiplies, before the tint. It is the function a filter layer runs on a pixel, so
  `Canvas::draw_image_filtered` under an opaque paint and a `ColorFilter` layer over the image draw the
  same picture. Under a translucent paint they differ by design: the draw filters the image and then
  fades it, the layer filters what was faded.
- A filter by a blend mode often comes to a product with one colour (`ImageColoring`,
  `record/image_source.rs`): `Modulate`, `DstIn` and `DstOut` to the sample times a colour, `SrcIn`, and
  `SrcAtop` of an opaque colour, to its alpha times one. That colour joins the tint and a bit of the read
  asks for the alpha alone, so a row of icons in as many colours is one draw. A product is not held to
  `0..=1` as a filter is, so a colour past that keeps its filter, and so does an image with a range or of half floats but for its
  alpha. A sprite's own colour lies beneath its image: the same, its two operands swapped.
- Any other filter is a uniform the draw binds at an offset of the frame's ring, in the pass its neighbours share.
  Images in a row under one filter are one draw.

### §5. No anisotropic sampler

- An image binds `samplers::LINEAR`, as a composited layer does. The points of §2 are the anisotropy,
  up to 4x, on every adapter alike.

### §6. The image shader

- `Shader::Image` asks for `TextureKey::standalone`: the draw's premultiplied entry, never packed into
  the atlas or into whole cells. An image whose own draw is in neither (a large one at `Low`, one with a range)
  serves both from one texture.
- The sampler tiles. `samplers::Tiling` gives each axis its tile mode as a hardware address mode
  (`ClampToEdge`, `Repeat`, `MirrorRepeat`), so a tile's last texel is interpolated with the first of the
  next at every level. The shader hands it the untiled place, whose derivatives have no step at a wrap.
- A decal is not an address mode: WebGPU has none, and `ClampToBorder` is a feature. The sampler clamps,
  and the shader takes away the share of the bilinear read that fell past the edge
  (`decalShare`), which is the read with transparent texels beside the image. The cubic drops the weights
  of the taps outside, and the nearest texel is there or not.
- The footprint is worked out at each pixel and not on the host, as §2 has it for an image draw: a
  textured mesh maps each triangle by a matrix of its own.
- A straight texel (§1) is premultiplied and weighed by the shader, which reads it at its centre: weighed
  alone there, and tiled by the sampler as any other. Loaded by index it is the same texel, but the
  integer remainders that tile an index cost Direct3D's compiler 1.45 s of each start on a Core i9-13900K
  (the fragment stage takes it 1.76 s with them and 0.31 s without). It is a flag of the draw's uniforms
  and not a pipeline, as the range is: a shader fill is a draw of its own, so no batch is broken by it,
  and each pipeline is a start's time.
- The range applies to the mean of the points, as in §4, with the gain map tiled by the same sampler and
  weighed over the points by the share of each inside a decal, as the colour is.
- A fragment program reads its images by the same functions (`include/tiled_read.wgsl`,
  [ADR-0564](ADR-0564-a-fragment-programs-image-is-tiled-by-the-sampler-and-read-at-the-footprint-it-names.md)),
  so a paint and a slot are one picture
  (`flui_image_matches_an_image_shader_under_every_filter_quality_and_tile_mode`); a slot applies no range
  ([gaps](../gaps.md#image-sampling-limits-adr-0457-leaves)).

### §7. Small images share a page that has levels

- A premultiplied or opaque `RGBA8` image of at most 256 texels a side that a draw reads at `Medium` or
  `High` is packed into an atlas page of five levels (`PageLevels::Five`), so different pictures drawn
  small are one call. One read at `None` or `Low` is packed into a page of one level: those qualities are
  the default, and pay nothing for the levels.
- An image takes whole cells of 16 texels, so each of its levels starts and ends on a whole texel of the
  page. The texels of its cells past its own edge repeat it, at every level. A page of levels has no
  gutter: each level is read at the clamp of §2, inside the cells.
- The CPU averages the levels as the image is packed (`PackedLevels`), at most 87 296 texels, and writes
  them with the page's other uploads. A chain on the GPU is a pass a level of each image.
- A level is the mean of two by two of the one before, each texel weighed by the part of it that the image
  covers (`PackedLevels`), so the levels of a page lie on whole texels of level zero and hold what those of a
  texture in whole cells do (§2).
- The first page of levels is 1024 texels a side, 5.6 MB, and each one after it 2048. Four pages of each
  kind are kept; an image past them has a texture and a chain of its own.
- An image shown at under a thirty-second of its size is read from the last level and aliases: it is then
  at most eight pixels.
- Rejected: the levels as rectangles of one page of one level, which the instance would need a second map
  for; levels on every page, which charges a third more memory and whole cells to applications that draw
  at `Low` alone; and gutters as wide as the last level's reach, which take 16 texels on each side of an
  icon.

### Consequences

- **Good:** an image of bytes costs one fetch a pixel at `None`, `Low` and an unscaled `Medium` or `High`,
  two between two levels, nine where the cubic magnifies. A draw minified along one axis more than the
  other takes up to four points, so at most eight fetches where the shader loaded thirty-two texels.
- **Good:** a crop is exact at every level the engine generates and an image at its own size is its own
  texels.
- **Good:** different small images at `Medium` or `High` share a call, a texture and its binding (§7).
- **Good:** a filtered image and its filter layer agree, and the filter runs once a pixel.
- **Good:** a photograph with a gain map is read as any other, with one fetch of its map a point and the
  gain's arithmetic once a pixel.
- **Good:** every image keeps its picture on every adapter: no read depends on
  `DownlevelFlags::ANISOTROPIC_FILTERING`.
- **Good:** on Direct3D 12, over 1920x1080 of images, no image draw is slower on a UHD 770 or an RTX
  3070 Ti. Against main an image of bytes takes 0.32 to 0.96 of the GPU time, one with a range 0.24 to
  0.82, a walked one 0.46 to 0.85.
- **Bad:** the frame that first draws an image reads its bytes once more, and writes a translucent
  image's once more, a band of rows at a time: 24 translucent images of 1023 texels a side take 70 ms of
  the container's CPU in an optimised build, the queue's copies of them included, where one copy of each
  whole image took 91.
- **Bad:** wgpu clears a texture before the first write that covers a part of it, so one written by bands,
  or in one piece beside its strips of repeats, is written twice on the GPU, and each piece is a staging
  buffer of the queue's.
- **Bad:** an image whose side is no multiple of 16 takes up to 15 more columns and rows with a chain, 3 %
  of 1000 texels a side, and one drawn by an image draw and by an image shader at `Medium` or `High` then
  holds two textures.
- **Bad:** an image that a program reads at `FilterQuality::None` and any other reader takes as a colour
  holds two textures, even where every texel of a decoded one is opaque: the key is made before the bytes
  are read. So does a small one drawn by an image draw, from the atlas, and by an image shader, a program or
  in a 3D scene, which read a texture of its own.
- **Bad:** a small image drawn both at `Low` and at `Medium` is on a page of each kind, and the first small
  image at `Medium` takes a page of 5.6 MB.
- **Bad:** a translucent image of half floats is walked.
- **Bad:** one translucent texel in blocks the device samples has the whole image walked, and so has an
  `ASTC` block whose ends carry an alpha, though it be one.
- **Bad:** the blocks of a `KTX2` image are read once more, as it is parsed.
- **Bad:** a gain between two texels is the gain of their mean and not the mean of their gains: an edge
  under a steep map moves by a fraction of a texel. The reference of a gain map is its image at its own
  size, where the two are one.
- **Bad:** on a window with no headroom the edge of an HDR highlight is steeper and lies further out: the
  colours past white on its ramp are all shown as white, where each texel was scaled before. A window
  with headroom shows the same ramp, since its presentation blit has always scaled what was drawn.
- **Bad:** premultiplied bytes keep fewer codes of a faint colour, which a filter that raises alpha
  shows: at an alpha of a quarter a step of the sample is four of the filtered colour. Skia and Impeller
  keep the same bytes.
- **Bad:** a filtered image whose filter is not linear changes along edges of translucent parts.
- **Bad:** an offscreen slot and a headless renderer build nothing ahead (ADR-0513 §4), so the first walked
  image they draw costs its frame a pipeline.
- **Bad:** the sampled route's shader asks each pixel whether the image has a range. Without the question
  an image that has none takes 1 to 5 % less there; composites of their own for them would save it, at
  as many pipelines again.
- **Bad:** a decal ends softly on both sides of its edge, over the reach of the read (one texel of the level
  read, the cubic's two), where `flui-engine` cut it on the edge: a decal that ends on a whole pixel is no
  longer sharp there. `FilterQuality::None` keeps the cut.
- **Neutral:** the instance grows from 80 to 96 bytes for the second level's clamp.

### Confirmation

- `flui-engine`:
  - `the_sampler_and_the_walk_read_the_same_picture`,
    `the_sampler_reads_premultiplied_and_opaque_images_and_the_walk_any_other`,
    `blocks_are_held_once_for_a_draw_and_a_program`,
    `blocks_nothing_reads_are_refused_once_for_a_draw_and_a_program`, `a_scale_between_two_levels_mixes_them`,
    `an_image_at_its_own_size_shows_its_texels` and
    `a_minified_crop_takes_nothing_from_its_neighbours` (`painter/tests/image_routes.rs`);
  - `subregion_sprite_and_nine_slice_clamp_with_zero_neighbor_bleed` and
    `bicubic_high_quality_matches_mitchell_weights_and_clamps_premul`
    (`painter/tests/image_sampling.rs`);
  - the tests of `painter/tests/packed_levels.rs` for §2 and §7, those of `resources/atlas/page_levels.rs` for
    §7, and `a_generated_level_is_the_area_mean_of_the_one_before` (`tests/mipmap_readback.rs`) for §2;
  - `a_filtered_image_is_what_the_filter_layer_over_it_draws` (`tests/mode_filter_readback.rs`);
  - the unit tests of `record/texel_read.rs`, which read the level, the share, the points and the
    clamps of a draw, and hold the constants the host packs a read with to the shader's;
  - `a_premultiplied_channel_is_the_nearest_code` (`resources/texture_cache.rs`);
  - `a_cut_out_in_a_3d_scene_shows_no_hidden_colour_along_its_edge` (`tests/scene3d_images_readback.rs`);
  - `a_gain_applies_to_the_interpolated_sample`, `an_hdr_colour_is_scaled_after_it_is_interpolated` and
    `the_cubic_keeps_a_highlight` (`tests/image_range_readback.rs`);
  - `an_image_shader_reads_its_tiled_plane` (`painter/tests/image_sampling.rs`), which draws every quality
    under pairs of tile modes, premultiplied and straight, beside the tiled plane weighed in `f64`, and
    `textured_vertices.rs` for a mesh's own coordinates;
  - `an_image_of_bytes_draws_with_one_pipeline_at_every_quality` (`gpu_context/warm_up_tests.rs`): one
    likely pipeline draws a translucent image, with a range or without.
- The PC's timings are taken by hand before a change of these shaders is merged; no test reads a time.

## Pros and cons of the options

### 1. An image premultiplied as it is uploaded

- Good, because the sampler reads what a decoder gives, translucent or not, and the common image needs
  no loop in a shader.
- Bad, because a walk stays beside the sampler for the texels the upload does not rewrite, and
  an image used both ways is held twice.

### 2. Straight texels kept, the sampler for an opaque image alone

- Good, because an image has one texture, whoever reads it.
- Bad, because every translucent image is walked. Built and measured first: on a UHD 770 and an RTX
  3070 Ti a walk whose one loop took its bounds from the instance and passed each texel through its range
  took 1.4 to 2.6 times as long as the loops it replaced over a translucent image at `Low` and `Medium`,
  and 1.5 to 3.3 times over the cubic. Kept for the images with a range alone, it took 2.0 times as long
  as `main` on the first and 1.2 to 1.3 times on the second.

### 3. The colour of transparent texels bled from their neighbours

- Good, because the texture still holds straight colour, which every shader can read.
- Bad, because colour and alpha interpolated apart and multiplied afterwards are not the interpolation
  of their product, so the edge of a cut-out is still wrong.

### 4. The image premultiplied by its decoder

- Good, because it runs off the frame's thread and the upload copies bytes as they are; Impeller does
  it there.
- Bad, because `Image` is what an application makes from pixels of its own and reads back: its bytes are
  straight by contract, and an image built with `Image::from_rgba8` has no decoder. A decoder that also
  says whether every texel is opaque would take the scan off the frame and let an opaque image keep one
  texture; it is open ([gaps](../gaps.md#image-sampling-limits-adr-0457-leaves)).

### 5. `textureSampleGrad` with an anisotropic sampler

- Good, because one instruction does the whole read.
- Bad, because the adapter chooses the level, the number of probes and their places, so a crop cannot be
  kept off its neighbours, and two adapters draw two pictures.

### 6. The level and the points worked out at each pixel

- Good, because the instance carries no second clamp.
- Bad, because the map is affine, so every pixel finds one answer again, in `f32`, where the host knows
  the crop and every level's side.

### 7. The range and the colour filter on each texel

- Good, because each reads the colour the image gives a texel, as ISO 21496-1 applies a gain map to an
  image at its own size.
- Bad, because each runs 4 to 32 times a pixel, a filter disagrees with the filter layer, and an image
  with a range cannot be read by the sampler; Skia applies both to the sampled colour, and Impeller its
  filter.

## More information

- Impeller premultiplies at decode:
  `flutter/flutter@44a626f4f0027bc38a46dc68aed5964b05a83c18 engine/src/flutter/lib/ui/painting/image_decoder_impeller.cc:200-222`
  (3.41.0), and filters the sampled colour: `engine/src/flutter/impeller/entity/shaders/filters/color_matrix_color_filter.frag:47-55`
  there.
- Skia's colour filter takes the source colour of a draw:
  `google/skia@b88b661b7fca3a45cf6d5d684d1259939eca1c71 include/core/SkColorFilter.h:27-31`
  (`chrome/m143`).
- Skia applies a gain map to the sampled base and the sampled map: `src/shaders/SkGainmapShader.cpp:41-43`
  and `146-151` there.
- To revisit when block-compressed images with an alpha channel are what an application's frames are made
  of: whether a photograph in `BC7` is opaque could be read from its blocks at load.
