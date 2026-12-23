# ADR-0472: A window snapshot is a ticketed copy of its retained image, answered once on the owner's thread

- **Status:** Implemented (2026-12-20)
- **Date:** 2026-12-17
- **Related:** [ADR-0305](ADR-0305-one-gpu-context-serves-every-surface-through-a-raster-executor.md)
  (the executor, its slots, their queues and settlements),
  [ADR-0464](ADR-0464-a-retained-frame-draws-into-its-retained-image-in-place-inside-its-one-submission.md)
  (the retained image),
  [ADR-0470](ADR-0470-a-colour-and-an-image-carry-wide-gamut-into-the-working-encoding-and-gradients-dither.md)
  (the working encoding, and the per-channel clip to a narrow target),
  [ADR-0403](ADR-0403-a-protocol-method-is-named-for-its-subject-or-its-instrument.md) (the
  protocol's methods)

## Context and problem statement

At `origin/main`:

| Fact | Evidence |
|---|---|
| Pixels come only from `HeadlessRenderer`, on a device of its own, with a blocking wait of up to 60 s that fails on WebGPU | `crates/flui-engine/src/headless.rs:609-687,1529-1551` |
| The runtime answers `window.screenshot` and `window.rendered_screenshot` with `NotSupported` | `crates/flui-runtime/src/ui_runtime/agent_serve.rs:502` |
| A window's retained image has `COPY_SRC` and holds the working pixels of the last frame drawn into it | `crates/flui-engine/src/frame/retained_target.rs:250-268` |
| The retained image is invalidated by a surface change, a direct frame and an unmanaged frame | `crates/flui-engine/src/frame/protocol.rs:311-313,598-601,717-719` |
| A hidden, minimised or occluded slot renders no frame | `crates/flui-engine/src/executor/command.rs:246-266` |
| A slot's inbox keeps only the latest command of each kind; its lifecycle queue keeps each, and a full queue hands the command back | `crates/flui-engine/src/executor.rs:8-10`, `executor/sender.rs:223-259` |
| wgpu drops a `map_async` callback during `Surface::configure` and leaves the buffer mapped | `crates/flui-engine/src/device/timestamps.rs:63-90` (`MapCallbackGuard`) |
| The flui-driver spec's "Presented-frame capture" specifies `window.screenshot` as a copy of the window's retained image without drawing a frame, waiting on the engine's snapshot API | `docs/plans/specs/flui-driver/design.md:352-360` |

Waiting for the next frame leaves a hidden window's request unanswered, which is the defect
eframe records on Wayland (emilk/egui#8776). A snapshot taken where no onscreen surface is
attached fails in Impeller on Android (flutter/flutter#198669).

The question: how does a window's owner get the pixels its last frame drew, without a second
device and without waiting, with every request answered?

## Decision drivers

- **The pixels of the last presented frame,** taken on the device that drew them.
- **No blocking wait on any thread,** WebGPU included.
- **Every request is answered exactly once,** on every exit, a hidden window included.
- **One owner of pending requests,** with a bound on them.
- **No frame is drawn to answer** when the image is already there.

## Considered options

1. Keep `HeadlessRenderer` as the only source.
2. Copy the window's retained image as it stands, in a submission of its own, at the executor's
   next turn.
3. Arm the next present to copy its surface texture.
4. Render the committed scene again into an offscreen target on the window's device.
5. The operating system's capture of the window.

## Decision

Chosen option: 2. The retained image survives while the window is hidden and holds what the last
frame drew, so a copy answers without a frame.
- Option 3 owes a frame, so a hidden window never answers (the earlier present-armed capture the
  flui-driver spec replaced).
- Option 4 draws twice and can differ from what was shown.
- Option 5 needs a permission on several systems, and is a driver lane already (`os.screenshot`).

### §1. One owner of pending requests

```rust
// crates/flui-engine/src/executor/snapshot.rs
pub struct SnapshotTicket(NonZeroU64); // minted per window by its owner through `IdMint`

#[non_exhaustive]
pub enum SnapshotAnswer {
    Pixels(SnapshotPixels),
    Refused(SnapshotRefusal),
}

#[non_exhaustive]
pub enum SnapshotRefusal {
    /// No valid retained image: no frame yet, a direct frame, or a surface changed since.
    NoImage,
    TooLarge,
    DeviceLost,
    /// The map did not complete within `SNAPSHOT_MAP_DEADLINE`.
    TimedOut,
    /// Refused by the owner: its slot detached or its executor stopped.
    SlotGone,
    /// Refused by the owner: four requests of this window are pending, or the queue is full.
    Busy,
}

impl RasterSender {
    pub fn snapshot(
        &self,
        slot: SlotId,
        ticket: SnapshotTicket,
        region: Option<DeviceRect>,
    ) -> Result<(), RasterSendError>;
}
```

The window's owner, the app host, keeps the table of pending tickets, at most four per window. A
fifth is refused `Busy` before anything is sent.
- The request goes on the slot's lifecycle queue, which keeps every command; a full queue hands
  it back, and the owner refuses it `Busy`.
- The executor answers each ticket it accepted exactly once, into a snapshot record of the slot
  beside its frame settlement ring. That record holds four answers, and the owner drains it in
  the same drain as frames.
- The owner removes a ticket on its first answer, and drops an answer for a ticket it does not
  hold.
- On `Detach`, and when the executor stops, the owner refuses `SlotGone` every ticket still in its
  table.

### §2. The copy

At the start of its next turn, the executor copies the slot's retained image (or `region` of it,
clipped to the image) into a staging buffer created for that request. It does this in a
submission of its own, then calls `map_async`. No frame is drawn. A hidden, minimised or occluded
slot answers the same way, since its image stays valid.
- **No valid retained image:** the slot answers `NoImage`. The owner then asks for one frame with
  `keep_image`, a field of the submitted frame that makes it a full draw into the retained image,
  marked valid as any retained frame is. The window's next frame request carries the ask to the UI
  runtime, which publishes its held scene with full damage as it does for a window whose content
  the platform lost, so a window with nothing new to draw draws that frame too. The owner sends
  the request again, once, after the first frame presented from that one on: a frame submitted
  before it may present later and leaves no image. A window that draws none within
  `KEPT_IMAGE_DEADLINE` (2 s: a hidden one, one a scene plugin draws) has the ticket refused
  `NoImage`, so a ticket never keeps its place.
- **Too large:** a copy whose bytes pass `MAX_SNAPSHOT_BYTES` (64 MiB) answers `TooLarge`.
- **The pixels:** the working image, RGBA8 sRGB or, under a wide grant, `Rgba16Float` extended
  sRGB (ADR-0470), before the output transform the presentation blit applies. `SnapshotPixels`
  names the format, the width and the height, holds the rows unpadded (one copy per row), and
  carries the stamp of the frame that last drew the image.

### §3. Completion without a wait

The map's callback stores its result in the request's cell and rings the executor's doorbell.
While a map is pending, the executor's idle wait has a deadline of 1 ms, and each turn polls the
device without waiting.
- A map not complete `SNAPSHOT_MAP_DEADLINE` (2 s) after its submission answers `TimedOut`. Its
  buffer is dropped, never reused, which covers a callback wgpu dropped.
- A lost device answers `DeviceLost` for every map in flight.
- The staging buffer lives only until its answer.

### §4. The protocol

`window.screenshot` sends a request with the part of its region inside the window, converted from
logical to device pixels at the window's scale and rounded out, and the answer names that part. A
region of zero area, or with no part in the window, answers `invalid_argument` before anything
is sent. The runtime encodes the pixels as 8-bit sRGB, clipping each
extended channel as ADR-0470 does for a narrow target, and answers with
`CaptureSource::Presented`, whose doc becomes "the working image of the last presented frame".
A connection sends the pixels as they are, `width` times `height` times 4 bytes in the frame
behind the answer (`image/x-rgba8`), and a client that wants a file writes the PNG. An encoder in
the runtime would add eight packages to every application, for a client that has one, and no
speed: for a surface of 3840 by 2160, copying the 33 MB took 14 ms and encoding them 34 ms in an
optimized build, and 1.8 s in one without optimizations. The bound of a payload is the bound of a
snapshot, 64 MiB, so a capture that was taken can be sent.
- `NoImage` after the one retry, and `DeviceLost`, answer the protocol's `gone` error with the
  reason; `TimedOut` answers `timeout`, and `Busy` answers `busy`.
- The headless host draws no pixels and keeps answering `NotSupported`.
- A later record decides `window.rendered_screenshot`, layer snapshots and drag images, and the
  gaps entry "No engine snapshot for drag images" stays until then.

### Targets

| Target | Bar | Held by |
|---|---|---|
| Frames drawn to answer a window with a valid retained image | 0 | `a_window_snapshot_copies_the_last_presented_frame` |
| Waits on the owner and raster threads | none: the request and the drain return at once | `an_idle_executor_completes_a_pending_map` |
| Answer of a 1920 by 1080 RGBA8 copy on an idle executor | within 50 ms on the Linux CI host | `an_idle_executor_completes_a_pending_map` |
| Staging memory per window | at most four buffers of `MAX_SNAPSHOT_BYTES` | `a_fifth_pending_snapshot_is_refused_busy` |

### Consequences

- Good, because a snapshot is one copy and no frame, a hidden window included.
- Good, because nothing blocks, so WebGPU answers too.
- Bad, because a window drawing direct frames answers `NoImage` once, then draws one retained
  frame.
- Bad, because the pixels come before the output transform, so under HDR they are not what the
  display receives.
- Bad, because a pending map keeps the executor polling every millisecond until it completes.

### Confirmation

- `a_window_snapshot_copies_the_last_presented_frame`: the bytes equal that frame's readback and
  carry its stamp, and no frame is drawn.
- `a_hidden_window_answers_its_snapshot`: a `Hidden` slot answers with its last frame's pixels.
- `a_snapshot_without_a_retained_image_is_refused_no_image`: the owner's one retry with
  `keep_image` then answers pixels.
- `an_idle_window_draws_the_frame_its_snapshot_waits_for`: a window with nothing to draw draws one
  full frame for its snapshot and none after it.
- `a_frame_submitted_before_the_kept_one_does_not_answer_the_snapshot` and
  `a_snapshot_whose_window_draws_no_frame_is_refused_at_the_end_of_its_wait`.
- `a_fifth_pending_snapshot_is_refused_busy` and `a_full_lifecycle_queue_refuses_busy`.
- `every_ticket_is_answered_once`: across a detach, a device loss and an executor stop, each
  ticket gets one answer, and a late answer is dropped.
- `a_dropped_map_callback_times_out_and_drops_its_buffer`.
- `an_idle_executor_completes_a_pending_map`: an executor with no frames owed answers within
  `SNAPSHOT_MAP_DEADLINE`.
- `a_wide_grant_snapshot_reports_its_format`.
- `window_screenshot_answers_through_the_runtime`, replacing the `NotSupported` assertion for that
  method.

## Pros and cons of the options

### 1. `HeadlessRenderer` only

- Good, because nothing changes.
- Bad, because it needs a second device and a blocking wait, and does not work on the web.

### 2. Copy the retained image as it stands

- Good, because it draws no frame, and a hidden window answers.
- Bad, because a direct frame keeps no image, and the image comes before the output transform.

### 3. Copy at the next present

- Good, because it reads the surface after the transform.
- Bad, because it owes a frame, and a hidden window never presents (emilk/egui#8776).

### 4. Render again offscreen

- Good, because it needs no presented image.
- Bad, because it draws twice and can differ from what was shown.

### 5. The OS capture

- Good, because it sees the window's decorations.
- Bad, because it needs permissions, and it is a lane already.

## More information

`docs/plans/specs/flui-driver/design.md:352-360` ("Presented-frame capture") specifies the protocol
half against this record.
