# ADR-0472: A snapshot is a ticketed copy on the window's device, answered through its slot's settlements

- **Status:** Proposed (2026-12-17)
- **Date:** 2026-12-17
- **Related:** [ADR-0305](ADR-0305-one-gpu-context-serves-every-surface-through-a-raster-executor.md)
  (the executor owns the device; a slot's frames settle into a ring its owner drains),
  [ADR-0464](ADR-0464-a-retained-frame-draws-into-its-retained-image-in-place-inside-its-one-submission.md)
  (the retained image and the frame's one submission),
  [ADR-0461](ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md)
  (the ledger a staging buffer is charged to),
  [ADR-0460](ADR-0460-a-frames-gpu-errors-reach-its-outcome-and-one-classification-and-one-owner-of-owed-damage-decide-the-retry.md)
  (device loss and its outcome)

## Context and problem statement

At `origin/main`:

| Fact | Evidence |
|---|---|
| Pixels come only from `HeadlessRenderer`, on a device of its own, with a staging buffer per capture and a blocking wait of up to 60 s | `crates/flui-engine/src/headless.rs:94-107,532-537,1221,1288-1311` |
| That wait fails on WebGPU, which cannot block | `headless.rs:1275-1279` |
| An application reaches it only through `flui::testing` | `src/testing.rs:118-119` |
| The protocol declares `window.screenshot` (`CaptureSource::Presented`) and `window.rendered_screenshot`, and the runtime answers both `NotSupported` | `crates/flui-protocol/src/method.rs:754-758`, `crates/flui-runtime/src/ui_runtime/agent_serve.rs:502` |
| A window's retained image is created with `COPY_SRC` | `crates/flui-engine/src/frame/retained_target.rs:188-196` |
| Drag images wait on an engine snapshot | `docs/gaps.md`, "No engine snapshot for drag images" |
| A slot's frames settle into a ring the owner drains on its own thread | ADR-0305 §5; `crates/flui-engine/src/executor.rs:6-18` |

So a snapshot of a live window renders the scene again on a second device with cold pipelines and
atlases, without the window's external textures or surface colour, and blocks its caller.

The question: how does an application or the development agent get the pixels a window shows, or
a layer of it, without a second device and without blocking?

## Decision drivers

- **The pixels the window shows,** on the device that drew them.
- **No wait on any thread,** WebGPU included.
- **Every request is answered:** with pixels, or a typed refusal on every exit.
- **Bounded:** pending requests and their staging memory have limits.
- **The frame path pays only when a snapshot is asked.**

## Considered options

1. Keep `HeadlessRenderer` as the only source.
2. A ticketed request to the window's slot: the executor copies the image the next frame presents
   into a staging buffer inside that frame's submission, maps it without waiting, and answers
   through the slot's settlements.
3. The same, but rendering the scene again into an offscreen target on the window's device.
4. The operating system's own window capture.

## Decision

Chosen option: 2. It reads the very image presented, costs one copy, and reuses the settlement
path every frame already takes. Option 3 renders the frame twice and can differ from what was
shown. Option 4 needs a permission on several systems, exists as a driver lane already
(`CaptureSource::Os`), and cannot capture a hidden window or a layer.

### §1. The request and its answer

```rust
// crates/flui-engine/src/executor/snapshot.rs
pub struct SnapshotTicket(NonZeroU64); // minted by the slot's owner, `IdMint`

pub enum SnapshotSource {
    /// The image the slot's next frame presents.
    Window { region: Option<flui_foundation::geometry::DeviceRect> },
    /// One layer subtree of the slot's committed scene, drawn alone.
    Layer { layer: flui_layer::LayerId, scale: f32 },
}

#[non_exhaustive]
pub enum SnapshotAnswer {
    Pixels(SnapshotPixels),
    Refused(SnapshotRefusal),
}

#[non_exhaustive]
pub enum SnapshotRefusal {
    DeviceLost,
    SlotReleased,
    SlotDetached,
    Busy,
    TooLarge,
    LayerGone,
}
```

`RasterCommand::Snapshot { slot, ticket, source }` asks. `SnapshotPixels` holds the width, the
height, the bytes with rows unpadded, the format and colour description of the image copied
(RGBA8 sRGB, or `Rgba16Float` extended sRGB under a wide grant), and the frame stamp it was taken
from. The answer settles into the slot's settlement ring beside frame settlements, matched to its
request by its ticket, and the owner drains it on its own thread.

### §2. A window snapshot copies the presented image

The executor marks the slot's next frame. That frame copies, inside its one submission and after
its last draw:
- the retained image, when the frame draws into one;
- the surface texture, when the frame draws straight into it and the surface lists `COPY_SRC`;
- otherwise the frame takes the retained path once, so there is an image to copy.

The copy goes into a staging buffer from a pool charged to ADR-0461's ledger, with rows padded to
`COPY_BYTES_PER_ROW_ALIGNMENT`. After the submission the executor calls `map_async` and never
waits: the device poll each turn already makes completes the mapping, and the slot's next drain
carries the answer. A slot with no frame owed is given one, as a request for a redraw.

### §3. A layer snapshot draws the subtree on the same device

A `Layer` source records the named subtree of the committed scene alone into a pooled offscreen
target at `scale`, on the window's device, in the executor's next turn, and copies it as §2 does.
Drag images and `window.rendered_screenshot` use it.

### §4. Every request is answered, and bounded

- A slot holds at most four pending snapshots; a fifth is refused `Busy`.
- A source whose image is over the device's texture limit, or whose staging bytes would pass the
  ledger's ceiling, is refused `TooLarge`.
- A device lost before the answer refuses every pending ticket `DeviceLost`; a released or detached
  slot refuses its tickets on that command; a layer not in the committed scene is `LayerGone`.

### §5. The protocol and the headless host

The runtime answers `window.screenshot` from a `Window` source (`CaptureSource::Presented`) and
`window.rendered_screenshot` from a `Layer` source over the root (`CaptureSource::Rendered`), and
the "No engine snapshot for drag images" entry in `docs/gaps.md` goes with the code. The headless
host answers both through the same executor path. `HeadlessRenderer` stays for tests that render
a scene with no window.

### Consequences

- Good, because a snapshot is the window's own pixels, at the cost of one copy.
- Good, because nothing waits, so WebGPU answers too.
- Bad, because a frame with a snapshot owed copies its image, and an idle window draws one frame
  to answer.
- Bad, because a direct-to-swapchain frame on a surface without `COPY_SRC` takes the retained path
  for that frame.

### Confirmation

- `a_window_snapshot_reads_the_presented_frame`: a headless window draws a known scene; its
  snapshot's bytes equal the frame's readback, with the frame stamp of that frame.
- `a_snapshot_never_blocks`: a snapshot answer arrives on a later drain, and no executor turn
  waits on a map.
- `a_fifth_pending_snapshot_is_refused_busy`.
- `a_lost_device_refuses_every_pending_snapshot`; `a_released_slot_refuses_its_snapshots`.
- `a_layer_snapshot_draws_the_subtree_alone`: a layer's snapshot matches the subtree drawn into an
  offscreen target, and a removed layer is `LayerGone`.
- `an_idle_window_snapshot_draws_one_frame`.
- `a_wide_grant_snapshot_reports_its_format`: under `Hdr` the answer is `Rgba16Float`.
- `window_screenshot_answers_through_the_runtime`: both protocol methods answer on the headless
  host.

## Pros and cons of the options

### 1. `HeadlessRenderer` only

- Good, because nothing changes.
- Bad, because a second device, cold caches, a blocking wait, and no web.

### 2. Copy the presented image

- Good, because exact and cheap, and the settlement path exists.
- Bad, because a frame owes a copy, and an idle window draws once.

### 3. Render again on the window's device

- Good, because it needs no presented image.
- Bad, because it draws twice and can differ from what was shown.

### 4. The OS capture

- Good, because it sees the window's decorations.
- Bad, because of permissions, hidden windows and layers.
