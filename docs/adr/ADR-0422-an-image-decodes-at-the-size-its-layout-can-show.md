# ADR-0422: An image decodes at the size its layout can show

- **Status:** Accepted (2026-12-09)
- **Date:** 2026-12-08
- **Revised:** 2026-12-23 (§7: an Exif orientation turns the image at decode)
- **Related:** [ADR-0387](ADR-0387-each-ui-runtime-keeps-one-image-cache.md) (the cache that keeps
  the decode; its one entry per source holds, §4),
  [ADR-0272](ADR-0272-widgets-run-background-work-through-a-capability.md) (the lane the decode
  runs on), [ADR-0250](ADR-0250-asset-registry-keeps-decoded-images.md) (the budget it is charged
  to)
- **Sources:** `flutter/flutter@3.50.1` (`ae9b586f34a8443573f82ef57c3bf914a908cbf7`),
  `coil-kt/coil` 3.x (`ConstraintsSizeResolver`, `Scale.FIT` and `Scale.FILL`)

## Context and problem statement

An `Image` decodes its source at full resolution and keeps that in its UI runtime's image cache,
whatever size it is shown at. A phone photo of 4032×3024 shown as a 120×120 avatar at a device
pixel ratio of 3 keeps 48.8 MB of pixels to show 360×270 of them (389 KB). The cache's mobile
budget is 64 MiB (`flui-assets`, `image_cache/loads.rs`), so the second such avatar evicts the
first, and a list of them decodes again on every scroll back.

Flutter 3.50.1 leaves this to the application. `Image.network`, `.asset`, `.memory` and `.file`
take `cacheWidth`, `cacheHeight` and `useLogicalCacheSize`, which wrap the provider in a
`ResizeImage` (`packages/flutter/lib/src/widgets/image.dart`;
`packages/flutter/lib/src/painting/image_provider.dart`, `ResizeImage` and `ResizeImageKey`).
Nothing is derived from the layout: an application that passes no size decodes in full
(flutter/flutter#132976, open, asks for exactly that). A `ResizeImage` also changes the image's
natural size, so an `Image` with `cacheWidth` and no `width` lays out at the cache size
(flutter/flutter#136508), and the decode-time resize is bilinear without prefiltering, which
aliases a large downscale (flutter/flutter#193779 and #92010, open). Coil on Compose derives the
size from the layout's constraints (`ConstraintsSizeResolver`) and decodes for fit or fill from the
content scale. FLUI's render object computes its own box, so the decode can compute that box
exactly instead of the constraints' maximum.

The question: how does an `Image` keep only the pixels its layout draws, without the application
naming a size, without changing its layout, and without aliasing?

## Decision drivers

- An application writes `Image::network(url)` and gets the saving; no size to compute.
- Layout and intrinsics do not depend on the decoded resolution: an `Image` takes the same box and
  answers the same intrinsic sizes at any decode size.
- The decode is never smaller than what the placement draws, for every `BoxFit`, alignment, repeat
  and nine-slice placement, and for constraints with a minimum on an unbounded axis.
- A downscale is filtered over the whole source area in premultiplied alpha: no aliasing at any
  ratio and no dark fringe at a transparent edge.
- A source has one cache entry (ADR-0387); a size change that needs no more pixels decodes and
  fetches nothing, and one that does decodes once per step, not once per frame of an animation.
- Every answer is matched to what asked for it: a late answer for a smaller size never replaces
  pixels for a larger one, and an answer for an old source never shows.
- The decode stays on the compute lane (ADR-0272); the frame path stays synchronous.

## Considered options

1. **Flutter's explicit size**: `Image::cache_size(width, height)` and a `ResizeImage` provider.
2. **The constraints' maximum** (Coil's `ConstraintsSizeResolver`): `Image` reads its constraints
   through a `LayoutBuilder` and decodes for the cover of their maximum.
3. **The box the render object will take**: `RenderImage` publishes the constraints it was laid
   out under and its placement; the decode, which knows the source's dimensions, computes the box
   `RenderImage` takes under them and the rectangle the placement draws in it, and keeps the
   pixels that rectangle needs.
4. **The platform's sampled decoders** (ImageIO's `CGImageSourceCreateThumbnailAtIndex` with
   `kCGImageSourceThumbnailMaxPixelSize`, Android's `ImageDecoder.setTargetSize`, WIC's scaler):
   the decode itself produces the smaller image.

The downscale, for options 1 to 3:

- a. `image::imageops::resize` with a triangle filter: 42 ms for 4032×3024 to 360×270, through
  an `f32` buffer of four times the source's RGBA8 bytes (`vertical_sample`).
- b. `fast_image_resize` 6.2, fixed-point SIMD convolution over `u8` with one transient buffer of
  at most the source's size: a box or triangle filter 6 ms on an opaque source, 34 to 40 ms on a
  translucent one, where premultiplying the source is most of it; a new dependency.
- c. `image::imageops::thumbnail`, an average over each source block: 7.6 ms, a dependency
  already; it sums a block's `u8` channels in `u32`, which overflows once a block spans more
  than 16.8 million source pixels (a 24 MP photo reduced to one pixel), panicking with overflow
  checks and wrapping without.
- d. A scaled JPEG decode (DCT scaling by 1/2, 1/4, 1/8), which also cuts the 95 ms decode:
  `zune-jpeg` 0.5.15, the decoder `image` 0.25 uses, has none; `jpeg-decoder`'s `Decoder::scale`
  has it, in a crate `image` left for `zune-jpeg`.

Measured in a cloud container (x86-64 with AVX2), release build, after a warm-up, on a synthetic
4032×3024 JPEG of 2.8 MB: decode 95 ms; a, b and c as above (b on a 4032×3024 RGBA8 buffer). A
phone is slower by a similar factor for each; the ratios are what the choice rests on.

## Decision

Option 3, with downscale b in premultiplied alpha.

1. **The render object reports, the state decides after the frame.** `Image` hands its
   `RenderImage` a `DisplayDemand`, a cell the `Image`'s state owns. After a layout whose folded
   constraints (its own `width` and `height` folded in by the `BoxConstraints::tighten` its
   `compute_size` applies) differ from the cell's, the render object writes them and registers
   the state's check with the `PostFrameHandle` the state acquired in `create_state` (a
   registration asks for no frame, ADR-0367). Nothing is scheduled from layout (the
   `RebuildHandle` rule, ADR-0078). The check runs after the frame, computes the size needed, and
   starts a load only when that size grows past the step shown; a resize that stays within a
   step does nothing. A queue that refuses the registration (its UI runtime retired) defers the
   whole source's load to the next build, never into layout. No `LayoutBuilder`: intrinsics and
   dry layout stay `RenderImage`'s.
2. **The request.** The check builds an `ImageRequest` from the cell's constraints in physical
   pixels at the device pixel ratio `build` read through `MediaQuery::device_pixel_ratio_of`
   (tracked, so a move to a screen of another ratio rebuilds and runs the check; the pipeline's
   ratio where no `MediaQuery` is above, read at each check and not tracked; a ratio that is not
   finite and positive reads as 1), and from the placement of the current view (a
   placement change repaints without a layout, so the cell does not carry it). Every first load
   waits for the first layout: one frame later than today, and one load where a request before
   layout could be clamped by the parent and load twice. `Image::full_resolution()` requests the
   source whatever the layout, for content shown under a zoom.
3. **The size kept.** On the compute lane, once the source has decoded and its dimensions are known,
   `ImageRequest::decode_size(source)` runs `RenderImage::box_size`, the associated function
   `RenderImage::compute_size` itself calls, to get the box (the request is built in
   `flui-widgets`, which sees `flui-objects`, and `flui-assets` holds it as a `Send` closure, as
   Flutter's `getTargetSize` callback), then the placement's drawn rectangle in it: a `BoxFit`
   scales by that fit's factors (two for `Fill`), a repeat draws copies at the same scale, and `BoxFit::None` and `ImagePlacement::Sliced` (whose
   `center` is in source pixels) need the full source. Each axis keeps the smallest step
   `source × 2^(-k/4)` (integer `k ≥ 0`, rounded up) at least as large as it is drawn, so each
   axis holds at most 19 % more than drawn (41 % of the area) for every placement, `Fill`
   included.
4. **One entry and one fetch per source.** The cache keeps one entry per source: its largest
   decode, the source's dimensions and, while that decode is below the source, the encoded bytes,
   charged to the budget and dropped first under moderate memory pressure. A load is per source,
   not per size: every request for a source joins its one fetch, and after the header the decode
   runs once at the per-axis maximum of the sizes its joined requests need. A request the entry
   covers is a hit. A larger one is an upgrade, decoded from the kept bytes with no fetch, or
   fetched again once pressure dropped them; a source has at most one upgrade in flight, and a
   request arriving during it waits for it and then asks for what is needed then, so a growing
   animation decodes at most twice past its first step. An upgrade whose source dimensions differ
   from the entry's (a file rewritten, a URL that answers another image) keeps the entry and
   answers it: the entry shows the image decoded first until it is evicted, as ADR-0387 states.
5. **The answer carries its ticket.** A load answers `DecodedImage { pixels, source_size }`, and
   the resolve transaction tags each request with the source generation it was made for. It
   publishes an answer of the current generation when nothing of that generation is shown yet, or
   when the answer covers the pixels of that generation shown on both axes and exceeds them on one;
   an answer of an older generation is dropped, as now, so a `gapless_playback` image shows
   the old source's pixels only until the new source's first answer, whatever its size. An
   upgrade asks for the per-axis maximum of the pixels shown and the size needed, so an answer
   that keeps its request covers the pixels shown and shows, whether or not a cache keeps its
   entry's size. A failed upgrade, a provider that panics in `cached`, `decode_job`,
   `resolve_async` or its future, or an upgrade answered short of the size it asked for or not
   shown, keeps the pixels shown and refuses that size: no size a refused one covers is asked
   again until the source changes or the `Image` remounts, and a generation keeps at most four
   refused sizes, folded into their per-axis maximum past that bound, so an offline resize starts
   no fetch per frame. A first load in flight is kept whatever the layout asks meanwhile, since its
   step is known only once its answer gives the source's size; that answer checks again, so a box
   that grew past the step loads once more after it.
   `ImageCacheKey` stays the source alone.
6. **The natural size is the source's.** `RenderImage` takes `source_size` apart from its pixels:
   its intrinsic size, `natural_size`, box and intrinsics read `source_size / scale`, and its
   paint maps the whole decoded image onto the rectangle the full source would fill, per axis, as
   `ImagePlacement::paint` already maps logical size to decoded pixels; a nine-slice's `center`,
   in source pixels, is scaled by the pixels' share of the source per axis. A layout whose
   constraints depend on the image's intrinsics (`IntrinsicHeight` above it) lays out first with
   the empty image's and upgrades once when the source size lands.
7. **The downscale.** `flui_painting::paint::Image::decode_at(bytes, size_for)` decodes in full
   under `Image::decode`'s limits and reduces through `fast_image_resize` (option b), in
   premultiplied alpha where the source has an alpha channel: a box filter where both axes keep
   one half or less, and a triangle filter, whose support widens with the ratio, where either
   keeps more, since a box there drops whole source columns; it returns straight alpha. Option b
   takes 6 ms where c takes 7.6 and does not overflow on a large block, and needs no buffer
   four times the source as a does. Beside the RGBA8 decode the reduction holds two buffers of at
   most the source's size (the premultiplied copy and one filter pass). The transient full
   decode is the cost option d or 4 would remove; it stays bounded by `MAX_DECODED_IMAGE_BYTES`,
   and one upgrade in flight per source bounds how many a growing image holds.
   A photo stored as its sensor read it, with an Exif orientation (a JPEG's, or a PNG's `eXIf`
   chunk before its pixels), is turned the way it is to be shown, so every size of §4 to §6 is the
   shown one. The pixels reduce as they are stored and turn after, so a turn moves only the pixels
   kept: in place for the four orientations that keep the axes, through one buffer of the kept size
   for the four that trade them. A turn at the draw would copy nothing, but nine-slices, repeats,
   the image atlas, a raster read-out and a gain map would each have to know of it. A model's texture
   is not turned: its texture coordinates address the pixels where the file stores them
   (`Image::decode_as_stored`).
8. **Custom providers.** `ImageProvider::resolve_async`, `cached` and `decode_job` take the
   `ImageRequest` and answer `DecodedImage`, a `DecodeJob`'s steps included. A provider that cannot
   choose a size answers its full decode with `source_size` equal to its pixels, and stays
   correct.

### Consequences

- Good, because an avatar list keeps a few hundred KB per image instead of tens of MB, with no
  argument in the application.
- Good, because the kept pixels are the drawn ones at most one step up, not the bound's cover: a
  4:3 photo contained in a square keeps 4:3 at the square's width, where a cover keeps 78 % more.
- Good, because layout and intrinsics do not depend on the decode (flutter/flutter#136508), and
  premultiplied filtering neither aliases (flutter/flutter#193779) nor fringes.
- Bad, because every keyed `Image` starts its first load one frame later than today.
- Bad, because `fast_image_resize` is a new dependency of `flui-painting`, with SIMD code of its
  own for each target.
- Bad, because a decode briefly holds the full source and its downscaled copy at once, until
  option d or 4 lands.
- Bad, because an entry below its source keeps its encoded bytes beside its pixels, until memory
  pressure drops them.
- Bad, because an `Image` drawn far smaller than its source's entry (a thumbnail after the detail
  view upgraded it) samples a larger texture than it shows; decoded images upload without
  mipmaps, so it is filtered by the engine's sampler alone until mipmapped uploads exist
  ([gaps](../gaps.md)).
- Bad, because content zoomed past its layout shows the step's pixels unless it asks for
  `full_resolution`.

### Confirmation

- `flui-assets`: a 400×300 source requested under tight 50×50 at a device pixel ratio of 2 keeps
  100×75 with `BoxFit::Contain` (drawn 100×75, `k = 8` on both axes) and 142×107 with
  `BoxFit::Cover` (drawn 133.3×100, `k = 6`), and reports 400×300 for both; two requests of
  different sizes joined to one fetch decode once at their maximum; a request the entry covers
  loads nothing; an upgrade decodes from the kept bytes without a fetch; an upgrade answering
  other source dimensions keeps the entry.
- `flui-painting`: `decode_size` for every `BoxFit`, a repeat, `Sliced`, and constraints with a
  minimum on an unbounded axis, each against the rectangle `ImagePlacement::paint` draws; a
  colour beside a transparent one keeps its colour in a reduction in premultiplied alpha; a
  reduction to 0.84 on either axis keeps a one-pixel stripe pattern's mean; a block of more than
  16.8 million source pixels keeps its colour; each of the eight Exif orientations, whole and
  reduced, at 8 and 16 bits and with a gain map, against the stored image turned apart; a model's
  texture stays as it is stored.
- `flui-widgets`: an `Image::memory` of a large source in a 50×50 box lays out and answers
  intrinsics as the full decode does, and its runtime's cache holds the step's bytes; growing the
  box past a step loads once and keeps showing the old pixels; shrinking loads nothing; a late
  smaller answer does not replace a larger one; a `gapless_playback` source change shows the new
  source's first answer; a failed upgrade is not retried per frame; a device pixel ratio change
  upgrades; a `Fill` box grown wider and shorter loads once and shows both axes; failures at sizes
  that do not cover each other are each asked once.

## Pros and cons of the options

### 1. Flutter's explicit size

- Good, because Flutter applications know it.
- Bad, because an application that passes no size keeps the full decode, which is the case this
  record is about (flutter/flutter#132976), and the size is in pixels derived from a layout the
  application does not see.

### 2. The constraints' maximum

- Good, because it needs nothing from the render object.
- Bad, because a `LayoutBuilder` answers zero intrinsics and no dry layout, so every `Image` loses
  them; and the cover of a maximum overshoots the drawn rectangle of a contained image and misses
  a minimum on an unbounded axis.

### 3. The box the render object will take

- Good, because the decode computes the box with the function the render object lays out with, so
  the kept size follows every placement exactly.
- Bad, because the render object writes a cell the widget reads, one more seam between the two.

### 4. The platform's sampled decoders

- Good, because the decode itself is smaller and faster, with no transient full image.
- Bad, because three decoders answer untrusted input three ways, and headless, Linux and the web
  have none; a later record can put it behind the same `ImageRequest`.

### a, b, c, d: the downscale

- a is correct and five times slower than c; b's fast mode is what c does, for a new dependency; d
  needs a JPEG decoder `image` no longer uses.
