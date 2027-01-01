# ADR-0100: Prepared GPU work and retained frame commit

- **Status:** Accepted (2026-10-01)
- **Date:** 2026-10-01
- **Supersedes:** ADR-0087 §4 only where it permits rendering into and invalidating
  the previous retained image before a replacement frame is prepared and submitted.
- **Superseded-by:**
  - [ADR-0461](ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md)
    for the byte quotas only: the GPU bytes of the listed prepared resources, the CPU
    bookkeeping bytes and the committed-plus-candidate footprint check.
  - [ADR-0464](ADR-0464-a-retained-frame-draws-into-its-retained-image-in-place-inside-its-one-submission.md)
    for Decision paragraph 2's distinct candidate seeded from the committed image and promoted on
    commit only: a retained frame draws into its one retained image in place inside its single
    submission. The domain's object and submission counts, device-loss invalidation and the
    distinction between GPU completion and surface present stand.
- **Related:** ADR-0006 (record/replay), ADR-0068 (presentation disposition),
  ADR-0091 (UI runtime and GPU ownership).
- **Revised:** 2027-01-01: the tests are named by the module that holds them.

## Context

The engine submits clear, backdrop, mask and blit work before its final encoder.
A late failure cannot undo these submissions. Invalidating an already modified
retained image forces a full repaint but cannot recover the last committed pixels.
CPU frame maintenance is also earlier than GPU completion: releasing resource
accounting there permits outstanding GPU work to exceed a stated quota.

## Decision

One instance-owned DeviceDomain coordinates managed painters on one device.
Preparation reserves resources before allocation and carries charges with the
prepared work. A consuming submission value binds commands and charges to that
owner; every production submission uses it. Submitted charges retire through GPU
completion, unsubmitted charges through discard. The domain counts prepared objects
and submissions, not bytes: every byte the engine keeps is charged by the holder
that made it to the painter's memory ledger (ADR-0461 §1), which releases a charge
once the domain reports its last submission complete.

A retained frame renders into a distinct candidate. A partial candidate is seeded
from the prior committed image before damage is repainted. Both images are charged
to the retained class of ADR-0461's ledger. A CPU preparation/submission failure discards the candidate
without changing the committed image; resources used by earlier submissions still
retire. Known damage remains owed. A successful submission sequence promotes the
candidate; this is a queue-order commitment, not physical display acknowledgment.
Device faults invalidate the generation: no previous image is promised usable after
device loss. GPU completion and surface present remain distinct observations.

This first implementation preserves the synchronous frame path and the existing
PresentOutcome meaning. It does not await GPU completion inside layout/paint.
Future presentation receipt changes require a separate cross-crate decision.

Raw Device/Queue access remains a trusted embedding interface. Scoped Rust
references do not prevent clone, destroy, or arbitrary submissions. Managed
accounting is enforced through the owner, not claimed as isolation from raw callers.

The prepared objects the domain counts are the immutable viewport/gradient
bindings, tessellated clip preparation and offscreen blur/mask parameters.
Recording has a separate per-painter arena-capacity/live-element budget,
shared across seals and scratch copies; it excludes allocator slack, DrawItem
metadata and upstream tessellation/image-processing allocations.

Managed outer frames own a submission scope. Work emitted by that synchronous
frame cannot rely on future browser callbacks to make an impossible object count
fit. Such refusal is a hard resource error; still-pending earlier frames may cause
transient backpressure. The initial scope also bounds total frame submissions,
independently of callbacks that happen to complete during native polling.

The prior-work backlog window is checked before a frame starts, not against every
submission of that frame. Its default is 64 pending submissions. The independent
cumulative frame allowance is the prepared object profile, 65,536 objects by
default, and each submission reserves one metadata object until completion.
This permits ordinary effect-heavy scenes while still bounding an endless public
frame even when callbacks retire continuously. Transient refusal preserves
runtime frame demand under ADR-0101. A frame's bytes are bounded by ADR-0461's
hard limit, which refuses a frame's foreground attachments past four budgets with
`PreparedResourceLimit`.

Submission and callback-registration panics quarantine accounting on the owner
and invalidate its domain. An early callback is latched until registration
succeeds. The first panic stays authoritative if both operations fail. Normal
completion releases a charge once. Quarantined bookkeeping survives until owner
teardown; its destruction does not report GPU completion or reclaimed VRAM.
The owner provides a final nonblocking progress opportunity. A persistent closing
service and bounded diagnostic resolver remain separate work; this decision does
not promise continued polling of raw device clones after their owner disappears.

## Verification

`FramePainter::begin_frame` (crate-private; the `testing` feature's benches call it)
is fallible and owns the same cumulative
submission scope until `finish_frame`; callback retirement cannot renew that
allowance mid-frame. Internal child painters only reset recording under their
parent's scope. Domain quarantine participates directly in the backend loss
predicate used by the native recovery loop, independently of the driver callback.

- Fail after an early submitted write to a candidate; previous committed readback
  stays unchanged, then a valid frame progresses with the owed damage.
- A candidate and its submitted uses keep one charge in ADR-0461's ledger through
  resize, replacement, discard and delayed completion; no CPU finish or timeout
  claims GPU completion.
- Two different blur calls and viewport sizes before final submission retain their
  own parameters. First failure propagates through the layer walk.
- Parent and offscreen painters share admission/ordering; independent device owners
  reject mixed charges. Closing/loss and late callbacks cannot double-release.
- Compare retained-frame memory/copy cost and ordered rendering against the recorded
  baseline. Update architecture and supersession metadata when the implementation
  passes its behavior and recovery tests.

The executable checks are `tests::gradient_blend_readback`,
`painter::tests`,
`prepared_quota_failure_and_retirement`,
`an_invalid_target_promotes_to_full` and `every_failure_boundary_retires_its_ticket`.
Private quota/fault seams exercise inaccessible failures; rendering assertions use
actual GPU readbacks. The [measurement record](https://github.com/vanyastaff/flui/blob/083b0f75da003030e908d107825e9f4db4e54437/docs/research/engine-foundation-measurements.ru.md)
distinguishes measured round trips, the candidate cost model and unmeasured targets.
