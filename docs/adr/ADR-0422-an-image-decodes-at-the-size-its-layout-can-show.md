# ADR-0422: An image decodes at the size its layout can show

- **Status:** Proposed
- **Date:** 2026-12-08
- **Related:** [ADR-0387](ADR-0387-each-ui-runtime-keeps-one-image-cache.md) (the cache that keeps
  the decode), [ADR-0272](ADR-0272-widgets-run-background-work-through-a-capability.md) (the lane the decode
  runs on), [ADR-0250](ADR-0250-asset-registry-keeps-decoded-images.md) (the budget it is
  charged to)
- **Sources:** `flutter/flutter@3.50.1` (`ae9b586f34a8443573f82ef57c3bf914a908cbf7`)

## Context and problem statement

An `Image` decodes its source at full resolution and keeps that in its UI runtime's image cache,
whatever size it is shown at. A phone photo of 4032×3024 shown as a 120×120 avatar at a device
pixel ratio of 3 keeps 48.8 MB of pixels to show 360×360 of them (518 KB): a list of twenty such
avatars passes the cache's 64 MB mobile budget with three, so the cache evicts while the list is
still on screen and decodes again on every scroll back.

Flutter 3.50.1 leaves this to the application. `Image.network`, `.asset`, `.memory` and `.file`
take `cacheWidth`, `cacheHeight` and `useLogicalCacheSize`, which wrap the provider in a
`ResizeImage` (`packages/flutter/lib/src/widgets/image.dart:460-813`,
`packages/flutter/lib/src/painting/image_provider.dart:1259-1487`). Nothing is derived from the
layout: an application that does not pass a size decodes in full (flutter/flutter#132976, open,
asks for exactly that). A `ResizeImage` also changes the image's natural size, so an `Image` with
`cacheWidth` and no `width` lays out at the cache size (flutter/flutter#136508), and the engine's
decode-time resize is bilinear without prefiltering, which aliases a large downscale
(flutter/flutter#193779, open; #92010, open).

The question: how does an `Image` keep only the pixels its layout can show, without the
application naming a size, without changing its layout and without aliasing?

## Decision drivers

- An application writes `Image::network(url)` and gets the memory saving; no size to compute.
- Layout does not depend on the decoded resolution: the box an `Image` takes is the same at any
  decode size.
- A downscale is filtered over the whole source area: no aliasing at any ratio.
- A size change that does not need more pixels decodes nothing; one that does decodes once per
  step, not once per frame of a resize animation.
- The cache key holds everything the pixels depend on (AGENTS.md "Before each push", item 5).
- The decode stays on the compute lane (ADR-0272), and the frame path stays synchronous.

## Considered options

1. **Flutter's explicit size**: `Image::cache_size(width, height)` and a `ResizeImage` provider.
2. **A bound from the layout constraints**: `Image` reads its constraints, folds in its own
   `width`/`height`, and asks the cache for a decode no larger than what that bound can show at
   the device pixel ratio, area-averaged, the natural size kept through the image's scale.
3. **The exact box from a header probe**: the cache reads the encoded header first, the `Image`
   lays out with the source's dimensions, and the decode is asked for at the laid-out box, as a
   browser's `<img>` with `sizes` does.

The downscale itself:

- a. `image::imageops::resize` with a triangle filter: 42 ms for 4032×3024 to 360×270 (this
  record's measurement below).
- b. `fast_image_resize` 5 with a Catmull-Rom convolution: 36 ms, a new dependency; its
  super-sampling mode: 2.3 to 3.5 ms.
- c. `image::imageops::thumbnail`, an area average over each source block: 7.6 ms, already a
  dependency.
- d. A scaled JPEG decode (libjpeg's 1/2, 1/4, 1/8 DCT scaling), which would also cut the 95 ms
  decode: `zune-jpeg` 0.5.15, the decoder `image` 0.25 uses, has no scaled decode.

Measured on this record's date in a cloud container (x86-64, AVX2), release build, one run after a
warm-up, on a synthetic 4032×3024 JPEG of 2.8 MB: decode 95 ms; a, b and c as above.

## Decision

Option 2, with downscale c.

1. **The bound.** `Image` builds through a `LayoutBuilder`. Its bound is the incoming constraints'
   maximum with the image's `width` and `height` folded in (`BoxConstraints::tighten`, as
   `RenderImage::compute_size` folds them), in physical pixels at the ambient
   `MediaQuery` device pixel ratio. An unbounded axis bounds nothing; with neither axis bounded
   the decode is the full source. A `DecodeBound` value carries the two optional axes.
2. **The size asked for.** Given the source's dimensions, read from its header on the compute
   lane, the decode scale is the largest needed by any bounded axis (`bound / source`), at most 1:
   the cover of the bound, which is at least the size every `BoxFit` but `None` draws. An image
   placed with `BoxFit::None` shows its natural size, so its bound is the source and it decodes
   in full. `Image::full_resolution()` asks for the source whatever the layout, for content shown
   under a zoom (`InteractiveViewer`, a `Transform` that scales up).
3. **Steps, not sizes.** Each bounded axis rounds up to the next step of a geometric sequence of
   ratio 2^(1/4) (about 19 %): a resize animation crosses a step every few frames, and the kept
   image holds at most 41 % more pixels than the exact bound. `DecodeBound` is built only through
   that rounding, so two bounds in one step are equal.
4. **Shrinking keeps what is shown.** A bound smaller than the one the shown pixels were decoded
   for asks for nothing: the image keeps its larger decode until it is remounted or its source
   changes. A larger bound asks for the new step and keeps showing the current pixels until it
   arrives, whatever `gapless_playback` says: the source did not change.
5. **The key.** The cache keys a decode by its source and its `DecodeBound`
   (`flui_assets::ImageSource` plus the bound in the cache's internal key), so two bounds of one
   source are two entries, each charged its own pixels. `ImageCacheKey`, the widget's subscription
   key, stays the source alone: a bound change is not a source change.
6. **The natural size stays the source's.** A decode reports the source's dimensions beside its
   pixels, and `Image` sets the render object's scale to `decoded / source` times the image's own
   scale, so `RenderImage::natural_size` and every layout read from it are what a full decode
   gives.
7. **The downscale.** `flui_painting::paint::Image::decode_within(bytes, bound)` decodes in full
   under the decode limits `Image::decode` holds and then averages each source block into one
   pixel (`image::imageops::thumbnail`), on the compute lane. The transient full decode is the
   cost option d would remove; it is bounded by `MAX_DECODED_IMAGE_BYTES` as today.
8. **Custom providers.** `ImageProvider::resolve_async` and `cached` take the `DecodeBound`.
   A provider whose source has no size to choose (a `DecodeJob` of its own) ignores it.

### Consequences

- Good, because an avatar list keeps a few hundred KB per image instead of tens of MB, with no
  argument in the application.
- Good, because the layout of an image does not depend on how it was decoded (the defect
  flutter/flutter#136508 documents).
- Good, because an area average does not alias at any ratio (flutter/flutter#193779).
- Bad, because the first load waits for the first layout, one build later than an `init_state`
  start: the same frame, as `LayoutBuilder` builds during layout.
- Bad, because a decode briefly holds the full source and the downscaled copy at once, until a
  scaled JPEG decode exists upstream.
- Bad, because content zoomed beyond its layout shows the decoded step's pixels unless it asks for
  `full_resolution`.
- Neutral, because two bounds of one source keep two entries until the cache's budget drops one.

### Confirmation

- A test in `flui-assets`: a 400×300 source asked for at a bound of 100×∞ keeps a 100×75 image
  whose reported source size is 400×300, under the bound's step; an unbounded request keeps
  400×300; two bounds in one step are one entry.
- A test in `flui-widgets`: an `Image::memory` of a large source inside a 50×50 `SizedBox` at a
  device pixel ratio of 2 lays out at the same size as a full decode, and the runtime's cache is
  charged the step's pixels; `CountingAllocator` shows the kept bytes.
- A test in `flui-widgets`: growing the box past a step loads once and keeps showing the old
  pixels until the new arrive; shrinking it loads nothing.
- `Image::full_resolution` and `BoxFit::None` keep the full source, each asserted by size.

## Pros and cons of the options

### 1. Flutter's explicit size

- Good, because it is what Flutter applications know.
- Bad, because an application that does not compute a size keeps the full decode, which is the
  case this record is about (flutter/flutter#132976).
- Bad, because the size is in pixels the application has to derive from a layout it does not see.

### 2. A bound from the layout constraints

- Good, because it needs nothing from the application and never asks for fewer pixels than the
  box can show.
- Bad, because a loose bound (a column as wide as the window) decodes for the bound, not for the
  box the image ends up in.

### 3. The exact box from a header probe

- Good, because it decodes exactly the pixels drawn, and the box can take the source's aspect
  before the decode lands.
- Bad, because a load becomes two answers (dimensions, then pixels), each of which can arrive
  late, after a source change or after the `Image` left: a second obligation per load that option
  2 does not have.
- Neutral, because option 2's bound is the upper limit of the same box; option 3 can refine it
  later without a change of key.

### a, b, c, d: the downscale

- a is correct but six times slower than c; b adds a dependency for a mode (super-sampling) that is
  what c already does; d needs a scaled decode `zune-jpeg` does not offer, a request for upstream.
