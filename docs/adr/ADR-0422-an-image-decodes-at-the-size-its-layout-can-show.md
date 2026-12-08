# ADR-0422: An image decodes at the size its layout can show

- **Status:** Proposed
- **Date:** 2026-12-08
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

- a. `image::imageops::resize` with a triangle filter: 42 ms for 4032×3024 to 360×270.
- b. `fast_image_resize` 5: Catmull-Rom 36 ms, super-sampling 2.3 to 3.5 ms; a new dependency.
- c. `image::imageops::thumbnail`, an average over each source block: 7.6 ms, a dependency
  already.
- d. A scaled JPEG decode (DCT scaling by 1/2, 1/4, 1/8), which also cuts the 95 ms decode:
  `zune-jpeg` 0.5.15, the decoder `image` 0.25 uses, has none; `jpeg-decoder`'s `Decoder::scale`
  has it, in a crate `image` left for `zune-jpeg`.

Measured in a cloud container (x86-64 with AVX2), release build, after a warm-up, on a synthetic
4032×3024 JPEG of 2.8 MB: decode 95 ms; a, b and c as above. A phone is slower by a similar
factor for each; the ratios are what the choice rests on.

## Decision

Option 3, with downscale c in premultiplied alpha.

1. **The render object publishes its demand.** `Image` hands its `RenderImage` a
   `DisplayDemand`, a cell the `Image`'s state owns. After each layout the render object writes
   the constraints it was laid out under, with its own `width` and `height` folded in (the
   `BoxConstraints::tighten` its `compute_size` applies), and its placement, when either changed
   since the last write; a change marks the `Image` for a rebuild through the rebuild handle it
   acquired in `init_state`. No `LayoutBuilder`: intrinsics and dry layout stay `RenderImage`'s.
2. **The request.** In `build` the state turns the demand into an `ImageRequest`: the folded
   constraints in physical pixels at the pipeline's device pixel ratio
   (`PipelineOwner::device_pixel_ratio`, acquired in `init_state`), and the placement. Before the
   first layout, an `Image` whose `width` and `height` are both set requests at once with those;
   any other `Image` requests after its first layout, one frame later. `Image::full_resolution()`
   requests the source whatever the layout, for content shown under a zoom.
3. **The size kept.** On the compute lane, once the source's dimensions are read from its header,
   `ImageRequest::decode_size(source)` runs `RenderImage`'s own box computation (moved to
   `flui-painting` beside `ImagePlacement`, so both call one function) to get the box, then the
   placement's drawn rectangle in it: a `BoxFit` scales by that fit's factor, a repeat draws
   copies at the same scale, and `BoxFit::None` and `ImagePlacement::Sliced` (whose `center` is
   in source pixels) need the full source. The kept size is the smallest step
   `source × 2^(-k/4)` (integer `k ≥ 0`, each axis rounded up) that is at least the drawn size on
   both axes, so the kept image holds at most 41 % more pixels than drawn and a resize animation
   crosses a step every few frames.
4. **One entry per source, upgraded in place.** The cache keeps one entry per source, holding its
   largest decode so far and the source's dimensions. A request whose kept size the entry covers
   is a hit; a larger one starts a load for its step and, when it lands, replaces the entry, which
   never shrinks. A load in flight is joined by a request it covers and not by a larger one, so a
   source has at most one load per step in flight. Network, asset and file sources keep no
   encoded bytes (ADR-0387), so an upgrade reads or fetches again; one happens only when an
   `Image` grows past its step.
5. **The answer.** A load answers `DecodedImage { pixels, source_size }`. The resolve transaction
   publishes an answer only for the current source generation, as it does now, and only when it
   covers the pixels shown: a late answer for a smaller step is dropped, and a growing `Image`
   keeps showing its current pixels until the larger step lands, whatever `gapless_playback`
   says, because the source did not change. `ImageCacheKey` stays the source alone.
6. **The natural size is the source's.** `RenderImage` takes `source_size` apart from its pixels:
   its intrinsic size, `natural_size`, box and intrinsics read `source_size / scale`, and its
   paint maps the whole decoded image onto the rectangle the full source would fill. No scalar
   rescale, so a decode of 1000×333 at 0.3 lays out exactly as the full decode.
7. **The downscale.** `flui_painting::paint::Image::decode_at(bytes, request)` decodes in full
   under `Image::decode`'s limits, premultiplies, averages each source block into one pixel
   (`image::imageops::thumbnail`), and returns straight alpha. The transient full decode is the
   cost option d or 4 would remove; it stays bounded by `MAX_DECODED_IMAGE_BYTES`.
8. **Custom providers.** `ImageProvider::resolve_async` and `cached` take the `ImageRequest` and
   answer `DecodedImage`. A provider that cannot choose a size answers its full decode with
   `source_size` equal to its pixels, and stays correct.

### Consequences

- Good, because an avatar list keeps a few hundred KB per image instead of tens of MB, with no
  argument in the application.
- Good, because the kept pixels are the drawn ones at most one step up, not the bound's cover: a
  4:3 photo contained in a square keeps 4:3 at the square's width, where a cover keeps 78 % more.
- Good, because layout and intrinsics do not depend on the decode (flutter/flutter#136508), and an
  area average in premultiplied alpha neither aliases (flutter/flutter#193779) nor fringes.
- Bad, because an `Image` without both `width` and `height` starts its first load one frame later
  than today.
- Bad, because a decode briefly holds the full source and its downscaled copy at once, until
  option d or 4 lands.
- Bad, because an upgrade of a network image fetches it again; the platform's HTTP cache may serve
  it.
- Bad, because content zoomed past its layout shows the step's pixels unless it asks for
  `full_resolution`.

### Confirmation

- `flui-assets`: a 400×300 source requested under tight 50×50 at a device pixel ratio of 2 keeps
  100×75 with `BoxFit::Contain` (drawn 100×75, step `k = 8`) and 142×107 with `BoxFit::Cover`
  (drawn 133.3×100, step `k = 6`), and reports 400×300 for both; a request the entry covers is a
  hit and loads nothing; a larger one replaces the entry, and a late smaller answer does not.
- `flui-painting`: `decode_size` for every `BoxFit`, a repeat, `Sliced`, and constraints with a
  minimum on an unbounded axis, each against the rectangle `ImagePlacement::paint` draws; a
  half-transparent edge averaged in premultiplied alpha keeps its colour.
- `flui-widgets`: an `Image::memory` of a large source in a 50×50 box lays out and answers
  intrinsics as the full decode does, and its runtime's cache holds the step's bytes; growing the
  box past a step loads once and keeps showing the old pixels; shrinking loads nothing; a source
  change during an upgrade shows only the new source.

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
