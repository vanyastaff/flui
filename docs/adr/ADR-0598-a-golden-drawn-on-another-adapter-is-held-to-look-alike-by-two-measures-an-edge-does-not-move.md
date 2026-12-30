# ADR-0598: A golden drawn on another adapter is held to look alike, by two measures an edge does not move

- **Status:** Implemented (2026-12-30)
- **Date:** 2026-12-30
- **Related:** [ADR-0400](ADR-0400-a-test-is-one-tester-over-a-connection-and-every-claim-has-one-instrument.md)
  §6 (a golden is exact on one named adapter; that stands, and this adds what an unnamed one is asked);
  [ADR-0244](ADR-0244-os-version-floors-and-gates.md) §1 (WARP, the adapter of a Windows runner)
- **Sources:** cited inline by address, read on 2026-12-30

## Context and problem statement

The engine's 27 goldens are drawn by the lavapipe of the CI image and compared exactly. On any other
adapter the holder could not verify a frame and skipped it, so a machine with a graphics card, and the
nightly runs on Metal and Direct3D 12, held none of them. The defects this leaves are those of one card: a
shader that a driver compiles to something else, a filter a backend samples otherwise.

Two cards that both draw a scene right do not draw the same bytes. Between lavapipe of Mesa 25.2.8 and
the references one pixel of an edge differs by up to 166 of 255, so a tolerance for each pixel that
passes a right frame passes a wrong one as well.

What does a frame drawn on an adapter the record does not name have to satisfy?

## Decision drivers

- One set of references: no picture for each card, driver or system (ADR-0400 §6).
- A small defect in a small part of the picture fails: a lost hairline, a shift by a pixel, a fade.
- A right frame passes on every card with one pair of limits, and nobody tunes them for one picture.
- A failure says where to look.
- It costs a contributor nothing: no tool to install, no GPU work of its own.

## Considered options

1. **A count of different pixels and the most they may differ**, as Skia Gold's fuzzy matching in
   Chromium, whose guide warns that it can pass what it should not
   (<https://chromium.googlesource.com/chromium/src/+/801bf2e0eb99e48bc6532462d801ed3fa86094de/docs/gpu/gpu_pixel_testing_with_gold.md>).
2. **The same with the edges masked out**, Gold's Sobel matching. It leaves out thin lines and glyphs,
   which are all edge.
3. **A perceptual metric averaged over the picture**, as Vello holds its CPU and GPU renderers to a mean of
   NVIDIA's FLIP under 0.1
   (<https://skia.googlesource.com/external/github.com/linebender/vello/+/ac91c19fb5dfa77ea8c6eff9129c7518bda05cd9/vello_tests/src/compare.rs>,
   <https://research.nvidia.com/publication/flip>). The mean of a picture hides what is wrong in a corner of it.
4. **References for each card**, rejected in ADR-0400 §6: no author can draw them all.
5. **Two measures, each of which a rounded edge leaves small and a defect does not.**

## Decision

Chosen option: 5, because it is the only one of the single-reference options that fails on a small local
defect without leaving edges out.

### §1. How alike two frames are is `flui_painting::pixels::Likeness`

- `beyond`: the most a channel of a pixel in one frame lies outside the range the other frame has in that
  pixel and the eight around it, taken both ways. An edge that falls to the other side of a pixel stays
  within the range, whatever its contrast. A line that is lost, a speck and a wrong colour do not.
- `drift`: the largest difference of the mean of a channel over any square of 16 by 16 pixels. It holds what
  the first cannot see: a shift, a fade, an edge whose weight is wrong all along.

Both say the pixel they were read at.

### §2. A record says how alike, or asks nothing of other adapters

The `[likeness]` table of a `goldens.toml` gives the most each measure may be. With it, a frame drawn on an
unnamed adapter is `GoldenOutcome::Alike`, or differs and fails the test with its images written. Without
it, the outcome stays `CannotVerify`. A new record has no such table: an application's author
adds it once their screens were seen on another card.

There is one table for a store and none for a picture, a card or a system: a card that needs more room has
a defect, or the measure has.

### §3. Alike is not verified

The named adapter is still compared exactly, and only it. Under `FLUI_REQUIRE_GOLDENS`, which the pull
request's job sets, a frame of another adapter is `CannotVerify` whatever it looks like, so an image of CI that
moves its rasteriser fails the job as before, and the job keeps the frames the new references are taken
from. Nothing drawn on another adapter is ever blessed.

### Limits of the engine's store

`beyond = 4`, `drift = 4.0`. The most each measure was, over the 27 pictures:

| Adapter | `beyond` | `drift` |
|---------|----------|---------|
| NVIDIA GeForce RTX 3070 Ti, Direct3D 12 and Vulkan | 2 | 2.8 |
| Intel UHD Graphics 770, Direct3D 12 and Vulkan | 2 | 2.8 |
| WARP, Direct3D 12 | 3 | 2.8 |
| llvmpipe of Mesa 25.2.8, Vulkan | 2 | 3.5 |

A picture moved by a pixel drifts by 6.8 or more. Faded by a twentieth, it lies 8 or more beyond, and with red
and blue exchanged 10 or more.

### Consequences

- Good, because a golden fails on the card that draws it wrong, on a contributor's machine and in the
  nightly run on Metal and Direct3D 12.
- Bad, because a defect fainter than the limits passes on every adapter but the named one: a blur of half a
  pixel in a scene of few edges, a gradient off by three levels.
- Bad, because a mean over a square is not what an eye sees: noise that evens out in 16 pixels and stays within
  its neighbours passes.
- Neutral, because Metal and mobile cards are not among the adapters measured.

### Confirmation

- `flui-engine`'s `golden` target: `a_small_defect_in_any_reference_is_not_alike` moves, fades and recolours each
  reference and holds it as another card's; it needs no GPU.
- `flui-painting`: the tests of `pixels/likeness.rs`, and
  `another_adapter_is_held_to_look_alike_where_the_record_says_how`.
- The `gpu` job of `nightly-platforms.yml` runs the engine's `golden` target on Metal and on WARP.
