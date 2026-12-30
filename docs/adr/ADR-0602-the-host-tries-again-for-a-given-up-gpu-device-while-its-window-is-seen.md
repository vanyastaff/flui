# ADR-0602: The host tries again for a given-up GPU device by itself, while its window is seen

- **Status:** Proposed (2026-12-30)
- **Date:** 2026-12-30
- **Supersedes:** once accepted, of [ADR-0267](ADR-0267-a-lost-gpu-device-is-rebuilt-on-a-backoff-and-given-up.md)
  the rule that a given-up device waits for the application or for the platform to take the window's
  surface and give it back (§4 and its consequences); and of
  [ADR-0305](ADR-0305-one-gpu-context-serves-every-surface-through-a-raster-executor.md) §8 the
  sentence "nothing retries on its own" and the probe that blocks the owner thread for a retry
- **Related:** [ADR-0244](ADR-0244-os-version-floors-and-gates.md) decision 1 (the
  probe over the backends), [ADR-0389](ADR-0389-the-frame-a-covered-window-owes-its-surface-is-asked-of-that-window.md)
  (a window nobody sees runs no frames)
- **Sources:** `flutter/flutter@3.50.4`; Chromium's `content/browser/gpu/gpu_process_host.cc` and
  `content/browser/gpu/fallback.md` on `main`

## Context and problem statement

A lost GPU device is rebuilt on a backoff of 16 ms to one second. After about twelve seconds of
failures, or about ninety when the driver hangs each request, the rebuild is given up (ADR-0267 §3).
From then on:

| Host | What brings the picture back today |
|---|---|
| Windows, macOS, Linux | the application calls `AppHandle::retry_render_device`; one that does not is stuck until it is started again |
| Android, iOS | the user leaves the application and returns, which nothing tells them to do |
| Web | not affected: it asks for a new context at each animation frame and gives nothing up |

The window keeps its last picture meanwhile. Input, timers, layout and the accessibility tree go on
under it, so the application answers a user who cannot see the answer.

The retry that exists runs `GpuContext::probe` on the owner thread and waits for it. That is bearable
for a call the application made, and not for one the user did not ask for: behind a driver that hangs,
it would hold the input of every window.

When does the host ask for a new device by itself, on which thread, and when does it stop?

## Decision drivers

- The user never has to leave the application, or know that they should, to see it again.
- A device that is gone for good costs nothing that a battery shows.
- Nothing runs for a window nobody sees: in the background, with the screen off, covered.
- The owner thread never waits for a driver in a retry nobody asked for.
- One rule for every native host, held where they already share code, and no new public entry.
- A retry can choose another backend, since the one that failed may be the cause (ADR-0305 §8).

## What others do

- **Flutter 3.50.4 does not recover.** A Vulkan submit that answers a lost device returns a cancelled
  status (`impeller/renderer/backend/vulkan/command_queue_vk.cc:53`), a frame that cannot be acquired
  is `kFailed` (`shell/common/rasterizer.cc:771`), and on Android `EGL_CONTEXT_LOST` is only logged
  (`shell/platform/android/android_egl_surface.cc:43`), all under `engine/src/flutter`. No retry
  schedule and no event for the application were found. The reports are open: an iOS application stays
  black until it is started again after a GPU hang (flutter/flutter#199200), and a Windows window
  stays white after its device is removed (flutter/flutter#198615).
- **Chromium forgives failures by time.** Its GPU process is started again after a crash; crashes are
  counted, each is forgiven after some minutes without another (`kForgiveGpuCrashMinutes`), and at the
  limit it falls back to the next backend and last to software, so time and another backend are both
  part of the cure.

## Considered options

1. The host tries again on a growing delay that ends, and at once when the user does something, only
   while a window is seen; the probe runs on a worker.
2. The executor never gives up, at a ceiling longer than a second.
3. Only the user's acts try again; no timer.
4. A public entry on Android and iOS like the desktop's, for the application to call.
5. The host draws a native notice with a "try again" button over the dead window.

## Decision

Chosen option: 1. It is the only one that brings the picture back both for a user who waits and for
one who touches the screen, that ends for a device that is gone, and that asks nothing of the
application author.

### §1 When the host tries

The raster host keeps one `DeviceReturn` for its context, beside the executor's record. It exists
while the device is `DeviceHealth::GivenUp`:

```rust
// flui-app, app::runner::raster_host::device_return (private)
enum DeviceReturn {
    /// The next try by the clock, `None` once the timed tries are spent.
    Waiting { tries: u32, next: Option<Instant>, acts_from: Instant },
    /// A probe is on its worker; its answer wakes the owner.
    Probing(ProbeWorker),
}
```

- **By the clock:** 4 s after the give-up, then 8, 16, 32, 64, 128 and 256 s after each failed
  answer: seven tries in about eight and a half minutes, then none.
- **At once on an act of the user:** a pointer pressed, a key pressed, an action from assistive
  technology, a resize, a window shown or given its surface back. An act within two seconds of the last
  answer waits for the end of those two seconds, so tapping a dead screen is not a loop. Acts go on
  working after the timed tries are spent, and do not start those again.
- **On the application's request:** `AppHandle::retry_render_device` stays as it is, without the two
  seconds, for an application that knows the driver was replaced.

An animation, a timer or a frame the tree asks for is not an act.

### §2 It costs nothing unseen

The next try is part of `RasterHost::window_deadline`, the deadline each native host already wakes
its loop for and counts in its frame gate. A window whose frames are off reports none (ADR-0389), so
with the application in the background, the screen off or every window covered there is no timer and no
probe. A window shown again is an act and tries at once.

### §3 The probe runs on a worker, one at a time

`GpuContext::probe` runs on a thread of its own and hands its answer over as a device request does
(`flui-engine`'s `device::worker`). The surface is still made on the owner thread, from the probe's
factory, as every surface is. A device that cannot present to the window is a failed try.

While a probe has not answered, no other starts, whoever asks: a driver that hangs costs one parked
thread for the life of the process and not one a try. An answer that comes after the device is healthy
again is dropped.

The owner sends the device in `RetryDevice` as today. The executor, its backoff and its commands do
not change.

### §4 What is seen, and what the application learns

- The window keeps its last picture. Layout, input and the accessibility tree go on, so a screen
  reader's user keeps a working application, and an action from it is an act of §1.
- The host adds no notice and no announcement: what to say about a failing screen, and in which
  language, is the application's.
- The `FrameFailureHandler` hears `DeviceLost { recovery: Abandoned }` once, at the give-up, on every
  host. Tries that fail afterwards report nothing more, and the log has them at `debug`. Only a failed
  answer to the application's own request reports it again, as today.
- When the device returns, the window is drawn whole and the log says so.

### Consequences

- Good, because a driver that takes minutes, or a phone's GPU process restarted by the system, comes
  back without the user doing anything unusual.
- Good, because Android and iOS need no entry of their own, and the desktop hosts stop depending on
  an application that calls one.
- Bad, because the delays are policy numbers with no measurement behind them: no device loss has been
  run on real hardware yet.
- Bad, because a hung driver keeps a parked thread. The rebuild has the same cost today.
- `DeviceRecovery::Abandoned` now means that the quick rebuild ended, not that nothing follows. Its
  documentation and `docs/gaps.md` say so in the change that builds this.
- `flui-embed` lends its device from the host application and is not covered: that application owns
  the device's return.

### Confirmation

Tests that lose the device on purpose, over the scripted slots and the stand-in renderer on a manual
clock:

- the schedule of §1: each delay, its end, an act before and after the two seconds, an act after the
  timed tries are spent, and an animation that is no act;
- a hidden window reports no deadline and starts no probe, and tries at once when shown;
- a probe that does not answer starts no second one, and the owner's turn returns meanwhile;
- a late answer to a healthy device is dropped;
- one `Abandoned` report for a give-up followed by seven failed tries;
- the same rows on the runner of each native host's frame gate that Linux runs.

On devices: a forced loss on Windows (`dxcap -forcetdr`) and on a phone, listed with the owner's
device runs.

## Pros and cons of the options

### 1. The host, on a delay that ends and on the user's acts (chosen)

- Good, because it covers the user who waits and the one who acts.
- Good, because the cost is bounded: seven probes, then only as many as there are acts.
- Bad, because it adds a state to the raster host and a thread for the probe.

### 2. Never give up

- Good, because it is a constant changed in one place.
- Bad, because it does not end: a device that is gone is asked for as long as the window is open.
- Bad, because it rebuilds on the same instance and never tries another backend.
- Bad, because a user who touches the screen waits out the ceiling.

### 3. Only on acts

- Good, because it needs no timer and costs nothing by itself.
- Bad, because a dashboard, a video or a map being followed stays frozen until someone touches it.

### 4. A public entry on phones

- Good, because the application knows best when to ask.
- Bad, because an application that does not call it stays blank, which is what desktops have today.

### 5. A native notice over the window

- Good, because a sighted user learns what happened.
- Bad, because each of the hosts needs a surface of its own above the dead one, words in every
  language and an accessibility story, for a state that §1 aims to end in seconds. It can be added
  later without changing this decision.
Meanwhile the window keeps its last picture. Its frames are held: timers, async work and keys still
reach the application, but no tree is committed, so the accessibility tree stays as it was, and
pointer input waits for a commit and is replayed all at once when the device returns, minutes later,
on a screen the user did not aim at.

The retry that exists runs `GpuContext::probe` on the owner thread and waits for it. That is bearable
for a call the application made, and not for one nobody asked for: behind a driver that hangs, it
would hold the input of every window.

When does the host ask for a new device by itself, on which thread, and when does it stop?

## Decision drivers

- The user never has to leave the application, or know that they should, to see it again.
- A device that is gone for good, or that comes back only to be lost again, costs nothing that a
  battery shows.
- Nothing runs for a window nobody sees: in the background, with the screen off, covered.
- The owner thread never waits for a driver.
- One rule for every native host, held where they already share code, and no new public entry.
- A retry can choose another backend or adapter, since the one that failed may be the cause
  (ADR-0305 §8), and only one that presents to the window.

## What others do

- **Flutter 3.50.4 does not recover.** A Vulkan submit that answers a lost device returns a cancelled
  status (`impeller/renderer/backend/vulkan/command_queue_vk.cc:53`), a frame that cannot be acquired
  is `kFailed` (`shell/common/rasterizer.cc:771`), and on Android `EGL_CONTEXT_LOST` is only logged
  (`shell/platform/android/android_egl_surface.cc:43`), all under `engine/src/flutter`. No retry
  schedule and no event for the application were found. The reports are open: an iOS application stays
  black until it is started again after a GPU hang (flutter/flutter#199200), and a Windows window
  stays white after its device is removed (flutter/flutter#198615).
- **Chromium forgives failures by time.** Its GPU process is started again after a crash; crashes are
  counted, each is forgiven after some minutes without another (`kForgiveGpuCrashMinutes`), and at the
  limit it falls back to the next backend and last to software, so time and another backend are both
  part of the cure.

## Considered options

1. The host tries again on a growing delay that ends, and at once when the user does something, only
   while a window is seen; the driver is asked on a worker, and the record lives in the raster host.
2. The executor never gives up: its own rebuild goes on at a ceiling longer than a second.
3. Only the user's acts try again; no timer.
4. A public entry on Android and iOS like the desktop's, for the application to call.
5. The host draws a native notice with a "try again" button over the dead window.

## Decision

Chosen option: 1. It brings the picture back both for a user who waits and for one who touches the
screen, it ends for a device that is gone, and it asks nothing of the application author. The record
lives with the raster host because everything it is decided from does: which windows are seen, what
the user did, and the factory that makes surfaces.

### §1 When the host tries

The raster host keeps one `DeviceReturn` for its context, so windows that share the context share it.
It is made when the executor gives the device up:

```rust
// flui-app, app::runner::raster_host::device_return (private)
struct DeviceReturn {
    /// Timed tries used since the first give-up.
    used: u32,
    /// The next try by the clock; `None` once the timed tries are spent.
    next: Option<Instant>,
    /// Before this instant an act waits.
    acts_from: Instant,
    /// The try under way.
    probe: Option<ProbeUnderWay>,
    /// Workers whose deadline passed and that have not ended.
    unanswered: ArrayVec<ProbeTicket, 3>,
    /// Since when the device renders again; the record ends five minutes later.
    healthy_since: Option<Instant>,
}
```

- **By the clock:** 4 s after the give-up, then 8, 16, 32, 64, 128 and 256 s after each failed
  answer: seven tries in about eight and a half minutes, then none.
- **At once on an act of the user:** a contact or button pressed, a key pressed, an action from
  assistive technology, a resize, a window shown or given its surface back. An act within two seconds
  of the last answer waits for the end of those two seconds, so tapping a dead screen is not a loop.
  Acts go on working after the timed tries are spent, and do not start those again.
- **On the application's request:** `AppHandle::retry_render_device` starts a try without the two
  seconds, for an application that knows the driver was replaced. A request during a try takes that
  try's answer as its own.

An animation, a timer or a frame the tree asks for is not an act. Acts are noted where every native
host already hands its input and its window events over, for a window and its popups alike
(`runner::owner_dispatch`), before the UI runtime decides whether to hold them.

**A device that comes back and is lost again does not start over.** The record outlives the return
and ends after five minutes without a loss, the time Chromium takes to forgive a crash. A give-up
before that goes on from `used`.

### §2 It costs nothing unseen

The next try is part of `RasterHost::window_deadline`, the deadline each native host already wakes
its loop for. A window whose frames are off reports none (ADR-0389), so with the application in the
background, the screen off or every window covered there is no timer and no try. A window shown again
is an act and tries at once.

The frame gate counts this deadline only once it is due. It counts a rebuild's deadline as soon as
there is one, which is right for a second and would make every wake during a wait of four minutes
draw a frame that is dropped. An answer that waits for the owner is due.

### §3 The driver is asked on a worker, and surfaces stay on the owner

ADR-0244's order of backends is walked in steps, by one function that the bootstrap's
`GpuContext::probe` runs too, so there is one order and not two. For each backend attempt:

1. **worker:** makes the instance and lists its adapters in the engine's order of preference;
2. **owner:** makes a surface over a window that is available now, keeps the first adapter that
   presents to it, and drops the surface in the same call;
3. **worker:** makes the device on that adapter, or on the next one that presents, or goes on to the
   next attempt.

A surface never crosses a thread, since macOS and iOS make one only on the main thread. An adapter
that cannot present is passed over inside the try, which is what finds the right one of two GPUs.
Where the system lets a window have one producer at a time (Android), the owner first releases the
given-up slot's surface; the compositor keeps showing the last buffer.

The owner sends the device in `RetryDevice` as today, and makes every surface with the new factory
once it is adopted. A window given its surface back while the device is given up waits for that too,
instead of being restored on a device that would refuse it. The executor, its backoff and its
commands do not change.

Each worker step has the deadline a rebuild's request has (`DEVICE_REQUEST_DEADLINE`, five seconds).

| Event | What follows |
|---|---|
| no attempt gave a device, a worker panicked, the system refused the thread, the executor refused the send, the adoption panicked | the try failed: the next delay, and two seconds before an act |
| a step passes its deadline | the try failed; its worker goes to `unanswered` |
| a worker in `unanswered` ends | its answer is dropped on that worker; a driver that answers again is worth asking, so the next try is due at `acts_from` |
| a try falls due with three workers unanswered | the try failed, with no thread started |
| an answer comes when the device is no longer given up, or its ticket is not the current one | it is dropped |
| the windows are hidden during a try | the answer waits, and is taken when one is seen |
| the executor dies, or the host retires | the record goes; no worker is joined |

### §4 What is seen, and what the application learns

- The window keeps its last picture, and its frames stay held as ADR-0267 §3 has it.
- **Pointer contacts are not replayed.** When the device is given up, each contact under way ends
  with a cancel, and what was held for a commit is dropped; a contact that begins afterwards is an act
  of §1 and nothing else. The user aims at an old picture, and ten taps on a dead screen are not ten
  orders. Keys and actions from assistive technology are delivered: they follow the focus and the
  accessibility tree, not the picture.
- The host adds no notice and no announcement: what to say about a failing screen, and in which
  language, is the application's.
- The `FrameFailureHandler` hears `DeviceLost { recovery: Abandoned }` once for a give-up, on every
  host. Tries that fail afterwards report nothing more, and the log has them at `debug`. Only a failed
  answer to the application's own request reports it again, as today.
- When the device returns, every window is drawn whole and the log says so.

### Consequences

- Good, because a driver that takes minutes, or a phone's GPU process restarted by the system, comes
  back without the user doing anything unusual.
- Good, because Android and iOS need no entry of their own, and the desktop hosts stop depending on
  an application that calls one.
- Good, because the application's own request no longer blocks the owner thread.
- Bad, because the delays are policy numbers with no measurement behind them: no device loss has been
  run on real hardware yet.
- Bad, because a driver that hangs keeps up to three parked threads, beside those the rebuild leaves.
- Bad, because the accessibility tree does not follow the application until the device returns, as
  today. A dead renderer's frames go on without drawing (ADR-0305 §9); doing the same here would
  spend a battery on frames nobody sees, and is left for its own decision.
- `DeviceRecovery::Abandoned` now means that the quick rebuild ended, not that nothing follows. Its
  documentation, `docs/gaps.md`, ADR-0267 and ADR-0305 §8 say so in the change that builds this.
- `flui-embed` lends its device from the host application and is not covered: that application owns
  the device's return.

### Confirmation

Tests that lose the device on purpose, over scripted slots whose probe a test can hold open, on a
manual clock:

- the schedule of §1: each delay, its end, an act before and after the two seconds, an act after the
  timed tries are spent, an animation that is no act, an act in a popup;
- a device lost again within five minutes goes on from the tries used, and one lost later starts over;
- a hidden window reports no deadline and starts no try, and tries at once when shown;
- a deadline minutes ahead leaves the frame gate clean, and a waiting answer does not;
- each row of the table in §3, the owner's turn returning while a worker is held;
- an adapter that cannot present is passed over in the same try (`flui-engine`);
- a window given back during a give-up gets its surface after the device is adopted;
- contacts: a cancel at the give-up, no replay at the return, a key delivered meanwhile;
- one `Abandoned` report for a give-up followed by seven failed tries.

On devices: a forced loss on Windows (`dxcap -forcetdr`) and on a phone, and that Android keeps the
last buffer of a released surface on screen, listed with the owner's device runs.

## Pros and cons of the options

### 1. The host, on a delay that ends and on the user's acts (chosen)

- Good, because it covers the user who waits and the one who acts.
- Good, because the cost is bounded: seven tries, then only as many as there are acts.
- Bad, because the raster host gains a record, and a try takes several owner turns.

### 2. The executor never gives up

- Good, because the executor already has a worker, a deadline and one record of its attempts.
- Bad, because it does not end: a device that is gone is asked for as long as the window is open.
- Bad, because it rebuilds on the instance the surfaces were made on, so it cannot try another
  backend without the owner, and knows neither what is seen nor what the user did.

### 3. Only on acts

- Good, because it needs no timer and costs nothing by itself.
- Bad, because a dashboard, a video or a map being followed stays frozen until someone touches it.

### 4. A public entry on phones

- Good, because the application knows best when to ask.
- Bad, because an application that does not call it stays blank, which is what desktops have today.

### 5. A native notice over the window

- Good, because a sighted user learns what happened.
- Bad, because each of the hosts needs a surface of its own above the dead one, words in every
  language and an accessibility story, for a state that §1 aims to end in seconds. It can be added
  later without changing this decision.
