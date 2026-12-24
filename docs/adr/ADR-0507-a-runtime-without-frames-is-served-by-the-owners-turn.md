# ADR-0507: A runtime whose windows nobody sees is served by the owner's turn, not by a frame

- **Status:** Implemented (2026-12-23)
- **Date:** 2026-12-23
- **Supersedes:** [ADR-0268](ADR-0268-the-ios-display-link-paces-the-backgrounded-pump.md) whole
  (the display link paces iOS's backgrounded pump);
  [ADR-0353](ADR-0353-production-is-paced-by-the-platform-and-a-frame-that-showed-nothing-waits-for-the-fallback.md)
  decision 5 and [ADR-0249](ADR-0249-the-android-loop-blocks-until-woken.md) decision 4 (Android
  alone paces that pump by a deadline, which its wake hook reports);
  [ADR-0366](ADR-0366-an-android-activity-runs-while-it-is-on-screen-and-a-process-runs-one.md)
  §1, its last paragraph and what §1 says of owner jobs only (a stopped Activity's wait for
  `Start`)
- **Related:** [ADR-0035](ADR-0035-lifecycle-consolidation-and-frames-enabled.md) §3 (frames off
  still serve background work: this record says who gives the turn),
  [ADR-0199](ADR-0199-presentation-sampling-recovery.md) (what that turn runs),
  [ADR-0343](ADR-0343-the-owner-promises-turn-deadlines-and-the-window-states-user-placement.md) §1 (the owner's turn
  deadline), [ADR-0389](ADR-0389-the-frame-a-covered-window-owes-its-surface-is-asked-of-that-window.md)
  (the one frame a covered window still draws)

## Context and problem statement

A runtime's posted jobs, commands, asynchronous tasks and timers were served by the frame of one of
its windows: with frames off, the frame ran `UiRuntime::pump_background` in place of drawing. A window
system that gives a window nobody sees no frame therefore stopped the application with it:

| Host | What gives the frame, and when it stops |
|---|---|
| Wayland | the surface's frame callback, which a compositor holds back for a surface nobody sees ([`wl_surface.frame`](https://wayland.app/protocols/wayland#wl_surface:request:frame)); FLUI keeps the request while the toplevel is `suspended` |
| Web | `requestAnimationFrame`, which a hidden page is not given ([HTML, rendering opportunity](https://html.spec.whatwg.org/multipage/webappapis.html#rendering-opportunity)) |
| macOS | the display pass, which AppKit does not run for a covered or minimized window |
| Android | the choreographer, not asked between `onStop` and `onStart` |

A player's position, a download's completion, a reconnect, an agent's request and a file picker's
answer waited until the user looked at the window again. A timer that came due did not even wake the
loop. iOS had worked round it with an owner turn that pumped every scene, those on screen included,
and Win32 and X11 give such a window frames all the same. Which turn serves a runtime that runs no
frames, and what bounds it?

## Decision drivers

- An application is not its window: what it was told to do goes on where the system lets the process
  run.
- One rule at the seam, for every host and the headless one, not one per runner.
- A window nobody sees costs no processor while there is nothing to do, and a task that asks for its
  next poll at once does not cost all of it.
- The frame path stays as it is: no lock, no extra turn for a window that is seen.

## Considered options

1. Leave it, and tell applications to keep such work in a service or on a thread.
2. Have each host give an unseen window frames from a timer of its own.
3. Serve the runtimes without frames from the owner's own turn, at one pace for the loop.
4. Serve every runtime from the owner's turn, a seen one too, and keep the frame for drawing alone.

## Decision

Chosen option: 3.

### §1 Who serves

While a runtime runs no frames (`UiRuntime::runs_frames`), its work is done in a turn of the owner
that carries no frame. `RuntimeHostServices::with_owner_turn` gives the runtime the way to ask for
one, from any thread. Its wake asks its window for a frame, and for that turn too while frames are off
(`FrameWaker::frames_enabled`). It asks once more when they go off, for what was queued while they
ran, and when they come back, so that its deadlines move with it. The scheduler asks for a frame as
they come back, and does so though one was asked for before: Win32 has spent that one on a window
nobody saw.

Every runner's `on_wake` calls `serve_unseen_runtimes`, which delivers
`RuntimeOperation::Background` to each runtime `OwnerHost::runtimes_without_frames` names. The
runtime's frame driver runs it (`OwnerEffects::background`), so what earlier frames, close guards and
finished writes left is settled in it as in a frame. A runtime with frames is left to its frames: a
job and the drawing it causes stay one turn. One whose own code is on the stack, running a modal loop
of the system, has the turn owed until that code returns.

A frame that a window system gives a window nobody sees all the same (Win32, X11) asks for that turn
and runs nothing itself, except the frame ADR-0389 owes a covered window.

### §2 When

`OwnerHost::next_wake` is the earliest deadline of the runtimes with frames, which the loop answers by
asking their windows for one. The others' (`OwnerHost::next_background_wake`) is part of the turn
deadline (`AppRuntime::turn_deadline`), which every host serves with a turn of the owner and no frame.

### §3 The pace

No present and no display bounds these turns, so `BackgroundPace` does, once for the loop: the first
turn runs at once, and one asked for sooner than 16 ms after the last is owed and reported as a turn
deadline. A deadline a turn left unserved waits for the pace as well, so it costs a turn per pace and
never a spinning loop. Nothing sleeps on the loop's thread (ADR-0353).

### §4 The headless host

A headless window that is covered, minimized or suspended gets no frame, and the one it asks for
meanwhile comes when it is seen again. A test therefore sees what the strictest window system does.

### Consequences

- Good, because timers, tasks, commands and agents of a covered, minimized or hidden application run
  on Wayland, macOS, the Web and Android, at once and without a frame.
- Good, because the four runners share one function and one pace. The Android runner's own pace, its
  redraw of a running window as an owner turn and iOS's pump of every scene are gone.
- Bad, because an application that polls while nobody sees it now spends the battery it was saved
  before. The lifecycle (`Hidden`, `Paused`) tells it when to stop.
- Neutral, because the system still decides whether the process runs: iOS suspends it in the
  background, Android may freeze it, and a browser gives a hidden page's timers a turn a second or
  less.

### Confirmation

- `flui-runtime`'s contracts, `unseen_runtime`: what a wake asks for, and what is asked for as the
  frames go off and come back.
- `flui-app`'s `app_it`, `runner_unseen`: a timer in a covered, a minimized and a suspended window, a
  task woken from a thread, work queued just before the covering, a task that asks for its next poll at
  once, an idle covered window, and a change drawn when the window is seen again.
- `flui-app`'s `frame_pacing.rs`, `background_pace_tests`: the pace.
- `flui-app`'s `native_linux`: an application on the native Wayland host whose toplevel the compositor
  suspends.
- A run on Android of a ticket dropped while a full-screen activity covers FLUI, which
  [`docs/platform-parity.md`](../platform-parity.md#app-lifecycle) owes.

## Pros and cons of the options

### 1. Leave it

- Good, because nothing changes.
- Bad, because a widget's own timer or task is where the work already is, and it stops without a word.

### 2. Frames from a timer in each host

- Good, because the runners stay as they are.
- Bad, because five hosts each need a pace, and a frame that no display gave reports frame times that
  mean nothing.

### 3. The owner's turn, for the runtimes without frames

- Good, because the hosts already give the turn and its deadline, and a test reaches all of it without
  a window system.
- Bad, because a runtime has two ways to be served, which one question (`runs_frames`) must tell apart.

### 4. The owner's turn, for every runtime

- Good, because there is one way, as in a browser's or Dart's event loop, whose timers and tasks know
  nothing of frames.
- Bad, because a seen window pays a turn for the work and another for its drawing, and what a job
  changes is drawn no sooner: the frame it asks for already does both within a refresh.
